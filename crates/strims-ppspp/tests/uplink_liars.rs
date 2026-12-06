// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What a lying neighbour's reports do to the uplink meter's readings, by
//! streams of observations: the bounds of the program's docs, with whatever
//! units it reports and whenever, beside honest links that report in time or
//! don't; what a lost frame's stall does; what a transport's unsent bytes do
//! where no unit counts; and a budget that reads the meter
//! over bursts that interleave, that leave whole, that fit a bucket and that
//! stand in a queue keeps its copies, beside a liar or not.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

mod uplink_streams;

use std::collections::BTreeMap;

use strims_ppspp::meter_obs::{Report, UnitReport};
use strims_ppspp::swarm_controller::legacy::scheduler_peer::push::seed::{
    ALLOC_CHECK_INTERVAL, CUT_UNBOUND,
};
use strims_ppspp::uplink_meter::program::{LINKS, Trace, UnitRule};
use uplink_streams::{
    BURST, Claim, Draw, Event, FIRST, Feed, IDS, PUSH, REPORT, Steady, UNIT, at_rate, claim, held,
    lg2,
};

// The program's constants that the docs' bounds are in.
const AGREE: f64 = 1.0 / 3.0;
const YIELD: f64 = 1.0 / (LINKS as f64 + 1.0);
const RAMP: f64 = 0.25;
const PLAUSIBLE: f64 = 2.5;
const SATURATED: f64 = 2.0;
/// What spans rounded to whole µs may move a reading, octaves.
const TOLERANCE: f64 = 0.01;

const C: f64 = 1_048_576.0;

fn steady(push: &[u64], excess: i64, unsent: u64) -> Steady<'_> {
    Steady {
        present: LINKS,
        excess,
        unsent,
        ..Steady::new(push)
    }
}

/// So many bytes a second on links of the shares `weights`, whole ones a
/// burst.
fn pushes(total: f64, weights: &[f64]) -> Vec<u64> {
    let sum: f64 = weights.iter().sum();
    weights
        .iter()
        .map(|w| (total * w / sum / 4.0).round() as u64 * 4)
        .collect()
}

/// The share of the pushed bytes a link of `push` has, as `E` takes it.
fn shares(push: &[u64]) -> Vec<f64> {
    let sum: u64 = push.iter().sum();
    push.iter()
        .map(|&p| (1.0 + p as f64) / (1.0 + sum as f64))
        .collect()
}

/// Two units alike of a link of a share of the bytes whose E is `rate`.
fn two(rate: f64, share: f64) -> Vec<Claim> {
    vec![at_rate(rate * share); 2]
}

/// The level where the balance of (lo, hi, bytes) is −`yields` of `total`.
fn level(links: &[(f64, f64, f64)], yields: f64, total: f64) -> f64 {
    let ramp = |x: f64| (x / RAMP).clamp(0.0, 1.0);
    let balance = |m: f64| -> f64 {
        links
            .iter()
            .map(|(lo, hi, w)| w * (ramp(lo - m) - ramp(m - hi)))
            .sum::<f64>()
            / total
    };
    let (mut a, mut b) = (5.0, 30.0);
    for _ in 0..80 {
        let m = (a + b) / 2.0;
        if balance(m) > -yields {
            a = m;
        } else {
            b = m;
        }
    }
    f64::midpoint(a, b)
}

/// The share of `all` bytes on links whose `hi` is under `most`.
fn under(links: &[(f64, f64, f64)], most: f64, all: f64) -> f64 {
    let of: f64 = links.iter().filter(|l| l.1 < most).map(|l| l.2).sum();
    of / all
}

// ---- A lying link's share of the bytes ----

/// Units of any kind, so many of them, each claimed so old, of the burst's two
/// or of ones before it, or of none that was pushed.
fn lies(d: &mut Draw) -> Vec<Claim> {
    let n = d.pick(&[0, 1, 2, 2, 3, 8, 40]);
    let kinds = [
        "fast", "slow", "bytes", "span", "released", "short", "honest",
    ];
    let kind = d.pick(&kinds);
    (0..n)
        .map(|_| {
            let kind = if d.chance(0.3) { d.pick(&kinds) } else { kind };
            let age = d.pick(&[0, 0, 100_000, 400_000, 2_000_000, -5, i64::MAX]);
            let unit = d.pick(&[0, 0, 0, -1, 1, -IDS, -2 * IDS, -5 * IDS, 500]);
            let whole = 16_384 + FIRST as u32;
            let (bytes, span) = match kind {
                "fast" => (whole, d.range(1_800.0, 50_000.0) as i64),
                "slow" => (whole, d.range(100_000.0, 3_000_000.0) as i64),
                "bytes" => (d.pick(&[u32::MAX, 2_000_000]), 50_000),
                "span" => (whole, d.pick(&[0, i64::MAX, i64::MIN, -70_000])),
                "released" => (whole, d.range(0.0, 300.0) as i64),
                "short" => (d.below(5_000) as u32, d.below(90_000) as i64),
                _ => (whole, d.range(20_000.0, 80_000.0) as i64),
            };
            Claim {
                unit,
                bytes,
                span,
                age,
            }
        })
        .collect()
}

/// Claims of the units of five bursts ago, reported too late to count.
fn late(claims: Vec<Claim>) -> Vec<Claim> {
    let of = |c: Claim| Claim {
        unit: c.unit - 5 * IDS,
        ..c
    };
    claims.into_iter().map(of).collect()
}

#[test]
fn a_lying_links_pull_is_its_shares_whatever_units_it_reports() {
    // A lying link of at most AGREE of the bytes beside honest ones whose
    // units read E within 0.2 octaves of C, after the cut. In two cells of
    // three some of those, or all, report nothing or only over a second late,
    // and weigh in the pushed bytes alone.
    let mut d = Draw(5);
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..600 {
        let k = d.pick(&[2, 3, 5, 8]);
        let rates: Vec<f64> = (0..k).map(|_| C * 2f64.powf(d.range(-0.2, 0.2))).collect();
        let mut weights: Vec<f64> = (0..k).map(|_| d.range(0.5, 1.5)).collect();
        let sum: f64 = weights.iter().sum();
        let w = d.range(0.02, AGREE - 0.005);
        weights.push(w / (1.0 - w) * sum);
        let push = pushes(C * d.range(0.05, 0.6), &weights);
        let of = shares(&push);
        let hold = C * 2f64.powf(if d.chance(0.5) {
            d.range(-2.3, -1.0)
        } else {
            d.range(-1.0, 1.5)
        });
        let silent = d.pick(&[0.0, 0.5, 1.0]);
        let silent: Vec<bool> = (0..k).map(|_| d.chance(silent)).collect();
        let mut liar = Draw(d.next());
        let (traces, _) = steady(&push, 0, 0).read(5, &held(16, hold, true), &mut |link, _| {
            if link == k {
                lies(&mut liar)
            } else if !silent[link] {
                two(rates[link], of[link])
            } else if link % 2 == 0 {
                late(two(rates[link], of[link]))
            } else {
                Vec::new()
            }
        });
        // The honest links' bounds, as their spans are rounded: lo a unit's
        // rate and hi its E.
        let others: Vec<(f64, f64, f64)> = (0..k)
            .filter(|&i| !silent[i])
            .map(|i| {
                let c = two(rates[i], of[i])[0];
                let lo = lg2(16_384.0 / (c.span as f64 / 1e6));
                (lo, lo - lg2(of[i]), push[i] as f64)
            })
            .collect();
        let all: f64 = push.iter().map(|&p| p as f64).sum();
        let counted: f64 = others.iter().map(|o| o.2).sum();
        let total = counted + push[k] as f64;
        let share = push[k] as f64 / total;
        let highest = level(&others, YIELD + share, total) - RAMP * YIELD;
        for t in &traces[5..] {
            let what = (t, k, w, hold / C);
            let cap = t.hold + lg2(PLAUSIBLE);
            // Of all the pushed bytes.
            let fell = under(&others, t.hold, all);
            let near = under(&others, cap, all);
            // It can't bring the reading under the hold where the others
            // don't, nor keep it up where enough of them fell ...
            let least = if fell < 0.01 { t.dl.max(t.hold) } else { t.dl };
            assert!(t.reading >= least - TOLERANCE, "{what:?}");
            let down = fell > AGREE + 0.01;
            if down {
                assert!(t.reading <= t.dl.max(highest) + TOLERANCE, "{what:?}");
            }
            // ... nor raise it where they are past the cap or silent, nor past
            // the cap or the level of the others.
            if near < 0.01 {
                assert!(t.reading <= t.dl.max(t.hold) + TOLERANCE, "{what:?}");
            }
            let most = t.dl.max(t.hold).max(highest.min(cap));
            assert!(t.reading <= most + TOLERANCE, "{what:?}");
            let moved = t
                .level
                .is_some_and(|l| (l - (level(&others, YIELD, total) - RAMP * YIELD)).abs() > 0.1);
            let alone = counted == 0.0;
            for (name, is) in [
                ("others over the hold", fell < 0.01 && !alone),
                ("others under it", down),
                ("others past the cap", near < 0.01 && !alone),
                (
                    "some silent",
                    (0.01..0.99).contains(&(counted / (all - push[k] as f64))),
                ),
                ("alone in the count", alone && t.level.is_some()),
                (
                    "alone, under the hold",
                    alone && t.level.is_some_and(|l| l < t.hold),
                ),
                (
                    "alone, within the cap",
                    alone && t.level.is_some_and(|l| l > t.hold && l < cap),
                ),
                ("moved", moved && !alone),
            ] {
                *seen.entry(name).or_default() += usize::from(is);
            }
        }
    }
    println!("{seen:?}");
    assert!(seen.values().all(|&n| n > 100), "{seen:?}");
}

#[test]
fn half_of_the_bytes_brings_the_reading_down_to_what_was_delivered_at_the_least() {
    let push = pushes(C / 4.0, &[1.0, 1.0]);
    let (traces, _) = steady(&push, 0, 0).read(4, &held(16, C, true), &mut |link, _| {
        two(if link == 0 { C } else { C / 2.2 }, 0.5)
    });
    let t = traces.last().unwrap();
    assert!(t.reading < lg2(C) - 0.5, "{t:?}");
    assert!(t.reading > t.dl - TOLERANCE, "{t:?}");
}

#[test]
fn a_liar_of_more_than_a_third_raises_the_reading_to_the_cap_at_most() {
    // The others past the cap, a link of a twentieth to a half of the bytes
    // that claims to be within it.
    let mut raised = [0, 0];
    for w in [0.05, 0.2, 0.3, 0.33, 0.35, 0.36, 0.4, 0.45, 0.5] {
        for says in [1.2, 1.5, 2.0, 2.4, 2.49, 3.0, 5.0, 8.0] {
            for others in [2, 4] {
                let mut weights = vec![(1.0 - w) / f64::from(others); others as usize];
                weights.push(w);
                let push = pushes(C / 4.0, &weights);
                let of = shares(&push);
                let mut rates = vec![8.0 * C; others as usize];
                rates.push(says * C);
                let (traces, _) = steady(&push, 0, 0)
                    .read(3, &held(16, C, true), &mut |i, _| two(rates[i], of[i]));
                let got = traces.last().unwrap().reading;
                let what = (w, says, others, got);
                assert!(got <= lg2(C * PLAUSIBLE) + TOLERANCE, "{what:?}");
                if w <= AGREE || says >= 3.0 {
                    assert!(got < lg2(C) + TOLERANCE, "{what:?}");
                }
                raised[usize::from(w > AGREE)] += usize::from(got > lg2(C) + 0.5);
            }
        }
    }
    assert!(raised[0] == 0 && raised[1] > 10, "{raised:?}");
}

#[test]
fn a_lying_link_neither_makes_a_queues_band_nor_breaks_one() {
    // Links held to `ratio` of what the node delivers by their own losses,
    // their writes backlogged and every sensor high, and a lying link of a
    // third of the bytes or less; all of those report in time, or half.
    for (k, ratio, silent) in [
        (4, 0.8, false),
        (6, 0.45, false),
        (8, 0.3, false),
        (4, 0.8, true),
        (6, 0.6, true),
    ] {
        let band = (1.0 / SATURATED..=SATURATED).contains(&ratio);
        for w in [0.05, 0.1, 0.2, 0.3] {
            for says in [0.05, 0.4, 0.8, 1.5, 1.9, 3.0, 20.0] {
                let mut weights = vec![(1.0 - w) / f64::from(k); k as usize];
                weights.push(w);
                let push = pushes(C, &weights);
                let (traces, _) = steady(&push, 100_000, 30_000).read(
                    4,
                    &held(16, 3.0 * C, true),
                    &mut |i, _| {
                        let rate = if i == k as usize { says } else { ratio };
                        let units = vec![at_rate(rate * C); 2];
                        if silent && i < k as usize && i % 2 == 0 {
                            late(units)
                        } else {
                            units
                        }
                    },
                );
                let t = traces.last().unwrap();
                let what = (k, ratio, w, says, t);
                assert!(t.reading >= t.dl - TOLERANCE, "{what:?}");
                // Of the links that count.
                let others = (1.0 - w) * if silent { 0.5 } else { 1.0 };
                if band && w / (w + others) < AGREE {
                    assert!(t.queue && t.reading == t.dl, "{what:?}");
                }
            }
        }
    }
}

#[test]
fn a_high_claim_breaks_no_queue_beside_links_that_say_nothing() {
    // Six equal links, their writes backlogged and every sensor high: one
    // (a sixth of the pushed bytes) claims eight times what the node delivers,
    // the others read in time but for the last `late_ones`, which report over
    // a second late.
    for late_ones in 0..=5 {
        for says in [0.8, 8.0] {
            let push = pushes(C, &[1.0; 6]);
            let (traces, _) =
                steady(&push, 100_000, 30_000).read(4, &held(16, 3.0 * C, true), &mut |i, _| {
                    let units = vec![at_rate(if i == 0 { says } else { 0.8 } * C); 2];
                    if i > 5 - late_ones {
                        late(units)
                    } else {
                        units
                    }
                });
            let t = traces.last().unwrap();
            assert!(t.queue && t.reading == t.dl, "{:?}", (late_ones, says, t));
        }
    }
}

// ---- Units that alternate, and units released ----

/// The last reading of three links of equal bytes after the cut, two honest at
/// `rates` times C and a third that reports `liar`'s units of a burst, the
/// hold at C; and the feed.
fn beside(rates: [f64; 2], liar: &mut dyn FnMut(i64) -> Vec<Claim>) -> (Vec<Trace>, Feed) {
    let push = pushes(C / 4.0, &[1.0; 3]);
    let of = shares(&push);
    steady(&push, 0, 0).read(6, &held(16, C, true), &mut |i, k| {
        if i == 2 {
            liar(k)
        } else {
            two(rates[i] * C, of[i])
        }
    })
}

#[test]
fn a_liar_that_alternates_moves_the_reading_no_further_than_its_claims_held() {
    // A third of the bytes, its units' claims of two values by turns: within
    // a report, report by report, and half a second by half a second.
    let fast = || two(20.0 * C, 1.0 / 3.0)[0];
    for slow in [0.3, 0.5, 0.9] {
        let slow = || two(slow * C, 1.0 / 3.0)[0];
        let of = |fast_now: bool| if fast_now { fast() } else { slow() };
        for (name, turns) in [
            ("in a report", (|_, u| u == 0) as fn(i64, i64) -> bool),
            ("by reports", |k, _| k % 2 == 0),
            ("by half seconds", |k, _| k / 2 % 2 == 0),
            ("by seconds", |k, _| k / 4 % 2 == 0),
        ] {
            for (rates, what) in [([1.6, 1.8], "over"), ([6.0, 7.0], "past the cap")] {
                let (traces, _) = beside(rates, &mut |k| (0..2).map(|u| of(turns(k, u))).collect());
                // The others read over the hold, and the liar is a third.
                let ts = &traces[5..];
                assert!(ts.iter().all(|t| t.reading >= t.hold - TOLERANCE), "{name}");
                if what == "past the cap" {
                    let high = |t: &Trace| t.reading <= t.dl.max(t.hold) + TOLERANCE;
                    assert!(ts.iter().all(high), "{name}");
                }
                // And no reading is past those of the two values held, the
                // faster claimed past everything and the slower under it.
                let hold_to = |c: &Claim| {
                    let (ts, _) = beside(rates, &mut |_| vec![*c; 2]);
                    ts.last().unwrap().reading
                };
                let (a, b) = (hold_to(&slow()), hold_to(&fast()));
                for t in ts {
                    assert!(
                        (a.min(b) - TOLERANCE..=a.max(b) + TOLERANCE).contains(&t.reading),
                        "{name} {what}: {} of {a} and {b}",
                        t.reading
                    );
                }
            }
        }
    }
}

/// A unit that reads released: 16 KiB past its first frame in 0.1 ms.
fn released() -> Claim {
    claim(16_384 + FIRST as u32, 100)
}

#[test]
fn a_liar_that_releases_its_units_sheds_its_own_bytes_alone() {
    // What the others read without a word of a third link's, pushed to all
    // the same.
    let (silent, mut silent_feed) = beside([1.6, 1.8], &mut |_| Vec::new());
    let alone = silent.last().unwrap();
    let slow = || two(0.5 * C, 1.0 / 3.0)[0];
    for (name, claims) in [
        ("all", vec![released(); 2]),
        ("many", vec![released(); 40]),
        ("and too short", vec![released(), claim(3_000, 9)]),
        ("and the one before", vec![slow(), released()]),
    ] {
        let (ts, mut feed) = beside([1.6, 1.8], &mut |_| claims.clone());
        assert_eq!(ts.last().unwrap(), alone, "{name}");
        // The other links' inputs are as without it, the node's sums too.
        let us = 6_200_000;
        let ctx = held(16, C, true);
        let a = feed.inputs(us, &ctx, UnitRule::Window);
        let b = silent_feed.inputs(us, &ctx, UnitRule::Window);
        let honest = |i: &strims_ppspp::uplink_meter::program::Inputs| {
            let mut l = i.links.clone();
            l.retain(|l| l.units[0].read_span > 1e-3 && l.units[1].read_span > 1e-3);
            l
        };
        assert_eq!(honest(&a), honest(&b));
        assert_eq!(honest(&a).len(), 2);
        assert_eq!(a.push_1s, b.push_1s);
    }
    // The latest unit that no released one follows leaves the link's bytes in
    // the count, with that unit's bounds.
    let (ts, _) = beside([1.6, 1.8], &mut |_| vec![released(), slow()]);
    let (held_to, _) = beside([1.6, 1.8], &mut |_| vec![slow(); 2]);
    assert_eq!(ts.last().unwrap(), held_to.last().unwrap());
    assert!(ts.last().unwrap().reading >= lg2(C) - TOLERANCE);
}

#[test]
fn a_released_unit_leaves_its_link_in_the_count() {
    // Six links of equal bytes after the cut, four of which have a unit
    // released by a loss that stalled the one before. With a third beside them
    // each is in the count, and of 5/6 of the pushed bytes; with none only the
    // first is.
    let push = pushes(C / 8.0, &[1.0; 6]);
    let of = shares(&push)[0];
    let ctx = held(16, C, true);
    // Under the hold, and counted.
    let says = C * 2f64.powf(-1.5);
    let run = |beside: bool, liar: bool, rule| {
        let steady = Steady {
            units: 3,
            ..steady(&push, 0, 0)
        };
        let (_, mut feed) = steady.read(5, &ctx, &mut |i, _| {
            let unit = two(1.2 * C, of)[0];
            let stalled = Claim {
                span: unit.span + 120_000,
                ..unit
            };
            match i {
                0 => vec![unit; 3],
                1..=4 if beside => vec![unit, stalled, released()],
                1..=4 => vec![released(); 3],
                _ if liar => vec![two(says, of)[0]; 3],
                _ => Vec::new(),
            }
        });
        feed.by(5_000_000, &ctx, rule)
    };
    let whole = run(true, false, UnitRule::Window);
    assert!(
        (whole.reading - lg2(1.2 * C)).abs() < TOLERANCE,
        "{whole:?}"
    );
    let first = run(false, false, UnitRule::Window);
    assert!((first.level.unwrap() - lg2(1.2 * C)).abs() < TOLERANCE);
    assert_eq!(first.reading, first.hold);
    // The sixth lies: it is too few of the pushed bytes to bring the hold down,
    // of the count a sixth, or half ...
    for beside in [true, false] {
        let t = run(beside, true, UnitRule::Window);
        assert!(t.level.unwrap() < t.hold - 1.0, "{t:?}");
        assert_eq!(t.reading, t.hold, "{t:?}");
    }
    // ... where by the other rule the four are out of both.
    for beside in [true, false] {
        let t = run(beside, true, UnitRule::Latest);
        assert!(t.reading < t.hold - 1.0, "{t:?}");
        // To what the lying link says, and no lower.
        assert!(t.reading > lg2(says) - 0.1, "{t:?}");
    }
}

/// Readings every 200 ms from 3 s on of six links' bursts of two units, in
/// each sixth of which the first units of `hit` links stall for `stall` µs and
/// the second are released: by a rule, over the hold of six copies, on an
/// uplink of `c` times it.
fn stalls(c: f64, stall: i64, hit: usize, rule: UnitRule) -> Vec<f64> {
    let hold = 6.5 * COPY / 0.7;
    let ctx = held(6, hold, true);
    let span = ((f64::from(UNIT) - FIRST) * 6.0 / (c * hold) * 1e6).round() as i64;
    let mut feed = Feed::new(6);
    for k in 0..48 {
        for link in 0..6 {
            feed.burst(k * BURST + PUSH, link, u64::from(2 * UNIT), k, 2);
            feed.probe(k * BURST + PUSH, link, 30_000);
            let units = if link < hit && k % 6 == 0 {
                [span + stall, 100]
            } else {
                [span; 2]
            };
            feed.report(k * BURST + REPORT, link, k, &units.map(|s| claim(UNIT, s)));
        }
    }
    (3_000_000..12_000_000)
        .step_by(200_000)
        .map(|us| feed.by(us, &ctx, rule).reading - lg2(hold))
        .collect()
}

#[test]
fn a_stall_brings_no_reading_under_the_uplink_or_the_hold() {
    // Neither the released units nor the ones that stalled count. The second
    // to a reading holds three or four bursts of a link that are reported, of
    // which at most one is hit, and the units of the others are read at the
    // link's share of the uplink, so that each link's E, and the reading, is
    // the uplink as without a stall.
    for c in [1.05, 1.3] {
        for stall in [60_000, 120_000, 250_000] {
            for hit in [1, 2, 3, 6] {
                let window = stalls(c, stall, hit, UnitRule::Window);
                let latest = stalls(c, stall, hit, UnitRule::Latest);
                for (w, l) in window.iter().zip(&latest) {
                    assert!(
                        (w - lg2(c)).abs() < TOLERANCE,
                        "{c} {stall} {hit}: {w}, Latest {l}"
                    );
                    // By the other rule a hit link is out till its next burst
                    // is reported, and where all six are the hold stands.
                    assert!((-TOLERANCE..=lg2(c) + TOLERANCE).contains(l), "{l}");
                }
            }
        }
    }
}

/// The last readings of six links of equal bytes, the last of which claims E
/// to be `says` times C to the end and the others, honest, from 4 s on report
/// `then` of a burst's claims.
fn alone(push: &[u64], says: f64, cut: bool, then: fn(Vec<Claim>) -> Vec<Claim>) -> Vec<Trace> {
    let of = shares(push);
    let liar = push.len() - 1;
    let ctx = held(16, C, cut);
    let (traces, _) = steady(push, 0, 0).read(7, &ctx, &mut |i, k| {
        if i == liar {
            two(says * C, of[i])
        } else if k * BURST < 4_000_000 {
            two(1.2 * C, of[i])
        } else {
            then(two(1.2 * C, of[i]))
        }
    });
    traces
}

#[test]
fn a_lying_link_alone_in_the_count_moves_no_reading_off_the_hold() {
    // The others of six fall silent, or report over a second late, still
    // pushed to: the lying link is all that counts, and a sixth of the pushed
    // bytes.
    let six = pushes(C / 8.0, &[1.0; 6]);
    let silent: fn(Vec<Claim>) -> Vec<Claim> = |_| Vec::new();
    for (name, then) in [("silent", silent), ("late", late)] {
        for says in [0.2, 0.6, 1.0, 1.7, 2.4, 3.0, 9.0] {
            let traces = alone(&six, says, true, then);
            // To 4.6 s the others' units of 3.755 s and before count.
            for t in &traces[..14] {
                assert!(t.reading >= t.hold - TOLERANCE, "{name} {says}: {t:?}");
            }
            for t in &traces[14..] {
                assert!((t.level.unwrap() - lg2(says * C)).abs() < TOLERANCE || says > 2.5);
                assert_eq!(t.reading, t.dl.max(t.hold), "{name} {says}: {t:?}");
            }
            // Before the cut it reads what it says up to the cap, and at least
            // the hold.
            for t in &alone(&six, says, false, then)[14..] {
                let (least, most) = (t.dl.max(t.hold), t.hold.max(t.cap));
                assert!((least..=most + TOLERANCE).contains(&t.reading), "{t:?}");
            }
        }
    }
    // Of a half of them it reads what it says, past the cap the hold.
    let halves = pushes(C / 8.0, &[1.0; 2]);
    for (says, want) in [(0.4, 0.4), (1.7, 1.7), (9.0, 1.0)] {
        let traces = alone(&halves, says, true, silent);
        let t = traces.last().unwrap();
        assert!(
            (t.reading - lg2(want * C)).abs() < TOLERANCE,
            "{says} {t:?}"
        );
    }
}

#[test]
fn a_lying_link_beside_seldom_reports_raises_no_reading() {
    // Six links of a 1 Mbit/s stream on an uplink of 7.5 copies, a whole unit
    // each every 265 ms, interleaved. Each neighbour reports every `every`, by
    // turns, and the last of them, if it lies, its units as of 3 times the
    // uplink (2.4 times the hold).
    const N: usize = 6;
    let (copy, period) = (125_000.0, 264_664);
    let uplink = 7.5 * copy;
    let us = |bytes: f64| (bytes / uplink * 1e6) as i64;
    for every in [250_000, 1_000_000, 2_000_000] {
        for lies in [false, true] {
            let mut feed = Feed::new(N);
            for link in 0..N {
                let (l, n) = (link as f64, N as f64);
                let mut unread = 0;
                for at in (53_000 * link as i64..30_000_000).step_by(every as usize) {
                    let mut units = Vec::new();
                    loop {
                        let taken = unread * period + PUSH;
                        let first_us = taken + us(4_292.0 * (l + 1.0));
                        let of = f64::from(UNIT) * n - 4_113.0 * (n - 1.0 - l);
                        let last_us = taken + us(of);
                        if last_us > at {
                            break;
                        }
                        let mut unit = UnitReport {
                            unit: (unread * IDS) as u32,
                            first_us,
                            last_us,
                            bytes: UNIT,
                            frames: Vec::new(),
                        };
                        if lies && link + 1 == N {
                            let c = at_rate(3.0 * uplink / n);
                            (unit.bytes, unit.first_us) = (c.bytes, last_us - c.span);
                        }
                        units.push(unit);
                        feed.taken(taken, link, u64::from(UNIT), unread, 0);
                        unread += 1;
                    }
                    let report = Report {
                        bytes: 0,
                        from_us: at - every,
                        to_us: at,
                        units,
                    };
                    feed.push(at + 20_000, Event::Report(link, report));
                }
            }
            let mut ctx = held(N, 1.0, true);
            ctx.copy_rate = copy;
            let mut counts = [0, 0];
            for us in (15_000_000..28_000_000).step_by(200_000) {
                let t = feed.by(us, &ctx, UnitRule::Window);
                counts[usize::from(t.level.is_some())] += 1;
                assert!(
                    t.reading <= t.hold + TOLERANCE,
                    "{every} {lies} at {us}: {t:?}"
                );
            }
            // Reports a second apart or more leave some readings no unit that
            // the node took in their second.
            assert!(counts[1] >= 20, "{every}: {counts:?}");
            assert_eq!(counts[0] > 0, every >= 1_000_000, "{every}: {counts:?}");
        }
    }
}

// ---- A backlog that no unit tells of ----

/// Six links of equal bytes, `total` a second, the budget uncut or cut, the
/// first's transport with `unsent` bytes, each probe's round trip `excess` µs
/// past the base and every neighbour's reports `claims`; their readings by
/// [`UnitRule::Window`], and the last by [`UnitRule::Latest`].
fn backlog(
    total: f64,
    cut: bool,
    (unsent, excess): (u64, i64),
    claims: &[Claim],
) -> (Vec<Trace>, Trace) {
    let push = pushes(total, &[1.0; 6]);
    let ctx = held(16, C, cut);
    let (traces, mut feed) =
        steady(&push, excess, unsent).read(6, &ctx, &mut |_, _| claims.to_vec());
    let latest = feed.by(6_000_000, &ctx, UnitRule::Latest);
    (traces, latest)
}

#[test]
fn a_backlog_with_no_link_that_counts_reads_the_hold_while_uncut() {
    // A low sensor's: no queue. The node carries a half of the hold, the cap
    // twice it, or three times the hold, which `dl` reads.
    for total in [C / 2.0, 3.0 * C] {
        let (traces, latest) = backlog(total, false, (1, 0), &[]);
        for t in &traces {
            assert_eq!((t.level, t.queue), (None, false));
            assert_eq!(t.reading, t.dl.max(t.hold), "{total}: {t:?}");
            assert_eq!(t.reading == t.dl, total > C, "{t:?}");
            assert!(t.reading < t.cap - 0.5, "{t:?}");
        }
        assert_eq!(latest.reading, latest.cap, "the reference's");
        // With nothing unsent it is the cap, and while cut the hold.
        for t in backlog(total, false, (0, 0), &[]).0 {
            assert_eq!((t.level, t.reading), (None, t.cap), "{total}: {t:?}");
        }
        for unsent in [0, 1] {
            for t in backlog(total, true, (unsent, 0), &[]).0 {
                assert_eq!(t.reading, t.dl.max(t.hold), "{total} {unsent}: {t:?}");
            }
        }
    }
    // With every sensor high it is a queue, under the hold.
    for t in backlog(C / 2.0, false, (1, 80_000), &[]).0 {
        assert!(t.queue && t.reading == t.dl && t.dl < t.hold, "{t:?}");
    }
    // With units that count it is what they say, and past the cap the cap.
    for (says, want) in [(0.6, 0.6), (1.7, 1.7), (9.0, 2.0)] {
        for unsent in [0, 1] {
            let (traces, _) = backlog(C / 2.0, false, (unsent, 0), &two(says * C, 1.0 / 6.0));
            for t in traces {
                assert!(
                    (t.reading - lg2(want * C)).abs() < TOLERANCE,
                    "{says} {unsent}: {t:?}"
                );
            }
        }
    }
    // Reported over a second late they count no more.
    for (unsent, want) in [(0, 2.0), (1, 1.0)] {
        let (traces, _) = backlog(C / 2.0, false, (unsent, 0), &late(two(0.6 * C, 1.0 / 6.0)));
        for t in &traces[5..] {
            assert!((t.reading - lg2(want * C)).abs() < TOLERANCE, "{t:?}");
        }
    }
}

#[test]
fn a_bin_that_ends_with_nothing_unsent_ends_a_backlog_for_a_second() {
    // The first link's transport has none unsent from 4 s to 4.2 s, at the ends
    // of two bins of the readings from 4.2 s to 5 s.
    let push = pushes(C / 2.0, &[1.0; 6]);
    let ctx = held(16, C, false);
    let mut feed = Feed::new(LINKS);
    for (us, unsent) in [(0, 1), (4_000_100, 0), (4_200_100, 1)] {
        feed.unsent(us, 0, unsent);
    }
    for k in 0..28 {
        for (link, &push) in push.iter().enumerate() {
            feed.burst(k * BURST + PUSH, link, push / 4, k, 2);
            feed.probe(k * BURST + PUSH, link, 30_000);
        }
    }
    for us in (2_000_000..=6_800_000).step_by(200_000) {
        let t = feed.read(us, &ctx);
        let clear = (4_200_000..=5_000_000).contains(&us);
        let want = if clear { t.cap } else { t.hold };
        assert_eq!(t.reading, want, "{us}: {t:?}");
    }
}

/// A budget at its checks, a second apart from 3 s to 14 s, for 20 viewers on
/// an uplink with room: what each copy's link takes a second is drained, but
/// for `unsent` bytes one neighbour leaves, and one reports its units in time
/// from a second on, if any.
fn beside_a_backlog(mut budget: Budget, unsent: u64, reports: Option<i64>) -> Vec<Budget> {
    let mut feed = Feed::new(LINKS);
    feed.unsent(0, 0, unsent);
    let mut out = Vec::new();
    for k in 0..14 * 4 {
        let us = k * BURST;
        for link in 0..budget.copies().min(LINKS) {
            feed.burst(us + PUSH, link, 2 * WHOLE, k, 2);
            feed.probe(us + PUSH, link, 30_000);
        }
        if reports.is_some_and(|s| k >= 4 * s) {
            feed.report(us + REPORT, 0, k, &[claim(UNIT, 4_000); 2]);
        }
        if k % 4 == 3 && k >= 4 * WARM - 1 {
            let n = budget.copies();
            let ctx = held(n, (n as f64 + 0.5) * COPY / 0.7, budget.cut);
            let t = feed.by(us + BURST, &ctx, UnitRule::Window);
            budget.check(t.reading, 20);
            out.push(budget);
        }
    }
    out
}

#[test]
fn a_backlogged_neighbour_keeps_an_uncut_budgets_copies_and_takes_none() {
    for start in [1, 4] {
        for (unsent, reports) in [(1, None), (0, None), (1, Some(0))] {
            let got = beside_a_backlog(Budget::new(start, false), unsent, reports);
            assert!(got.iter().all(|b| !b.cut), "{got:?}");
            let got: Vec<_> = got.iter().map(Budget::copies).collect();
            println!("{start}, unsent {unsent}, reports {reports:?}: {got:?}");
            if unsent > 0 && reports.is_none() {
                assert!(got.iter().all(|&n| n == start), "{got:?}");
            } else {
                assert!(got.is_sorted() && got[9] >= 20, "{got:?}");
            }
        }
    }
}

#[test]
fn a_budget_that_comes_to_read_the_hold_with_its_copies_kept_grows_again() {
    // Of 1.8 copies, or 2.9: the hold pays for half a one past the whole ones,
    // over a tenth less. One neighbour's unsent bytes hold it till 8 s, when
    // one reports its units in time, at over 2.5 times what one or two pay for.
    for (slots, copies) in [(29, 1), (31, 1), (46, 2)] {
        let budget = |slots, cut| Budget {
            slots,
            cut,
            unbound: 0,
        };
        let got = beside_a_backlog(budget(slots, false), 1, Some(8));
        println!("{slots}: {got:?}");
        assert!(got.iter().all(|b| !b.cut), "{got:?}");
        let (held, reads) = got.split_at(check_at(9));
        let half = 16 * copies + 8;
        for b in held {
            assert!((half - 1..=half).contains(&b.slots), "{b:?}");
            assert_eq!(b.copies(), copies);
        }
        assert!(reads[4].copies() >= 20, "{got:?}");
        // Cut as it was lowered, it would stay there.
        for b in beside_a_backlog(budget(half, true), 1, Some(8)) {
            assert_eq!((b.copies(), b.cut), (copies, true), "{b:?}");
        }
    }
}

// ---- A budget in a loop ----

/// A frame's bytes after a unit's first, and the first's.
const FRAME: u64 = 4_113;
const FIRST_FRAME: u64 = 4_292;
/// A whole unit, and a copy's burst of two.
const WHOLE: u64 = FIRST_FRAME + 7 * FRAME;
/// A copy's rate, and the bytes a whole copy takes a second.
const COPY: f64 = 286_720.0;
const TOOK: f64 = 8.0 * WHOLE as f64;
/// The bytes a cable bucket's peak lets out a second, and its depth in
/// seconds of the uplink.
const PEAK: f64 = 12_500_000.0;
const BUCKET: f64 = 0.125;
/// The seconds of a budget's first copies before its first check.
const WARM: i64 = 3;
/// How long a standing queue keeps a probe, µs.
const STANDING: i64 = 80_000;

/// How bursts leave an uplink.
#[derive(Clone, Copy, Default)]
struct Link {
    uplink: f64,
    bucket: f64,
    whole: bool,
    /// Past what the uplink carries its queue stands.
    queues: bool,
    /// A whole burst's probes wait behind the links' before it.
    waited: bool,
}

impl Link {
    /// When the `sent`-th byte of a burst is out, s.
    fn out(&self, sent: f64) -> f64 {
        let depth = self.bucket * self.uplink * PEAK / (PEAK - self.uplink);
        if sent <= depth {
            sent / PEAK
        } else {
            depth / PEAK + (sent - depth) / self.uplink
        }
    }

    /// Each of `n` links' reads of the frames of a burst, whole copies, µs.
    fn reads(&self, n: usize) -> Vec<Vec<i64>> {
        let size = |j: usize| {
            if j.is_multiple_of(8) {
                FIRST_FRAME
            } else {
                FRAME
            }
        };
        let mut reads = vec![vec![0; 16]; n];
        let mut sent = 0;
        for x in 0..n * 16 {
            let (i, j) = if self.whole {
                (x / 16, x % 16)
            } else {
                (x % n, x / n)
            };
            sent += size(j);
            reads[i][j] = (self.out(sent as f64) * 1e6).round() as i64;
        }
        reads
    }
}

/// The copies a budget (as the meter bench's: up at once, down where a tenth
/// under) holds from `n` on over `checks` a second apart, the first after 3 s
/// of them, on links whose last, with `liar`, reports the two units it gives.
fn budget(
    mut n: usize,
    link: Link,
    mut cut: bool,
    checks: i64,
    liar: Option<[Claim; 2]>,
) -> Vec<usize> {
    let mut feed = Feed::new(LINKS);
    let mut out = vec![n];
    for k in 0..LINKS {
        feed.probe(0, k, 30_000);
    }
    for s in 1..checks + WARM {
        let over = link.queues && n as f64 * TOOK > link.uplink;
        let reads = link.reads(n);
        feed.unsent(s * 1_000_000, 0, if over { 60_000 } else { 0 });
        let took = if over { link.uplink / n as f64 } else { TOOK };
        for b in 0..4 {
            let us = s * 1_000_000 + b * BURST;
            for (i, r) in reads.iter().enumerate() {
                // A backlogged link takes its bytes as they drain.
                let takes = if over { 10 } else { 2 };
                for k in 0..takes {
                    let us = us + PUSH + if over { k * BURST / takes } else { 0 };
                    let bytes = (took / 4.0 / takes as f64) as u64;
                    feed.taken(us, i, bytes, s * 4 + b, 2 * k / takes);
                }
                let stands = if over { STANDING } else { 0 };
                let behind = if link.whole && link.waited && i > 0 {
                    reads[i - 1][15]
                } else {
                    0
                };
                feed.probe(us + PUSH, i, 30_000 + stands + behind);
                // Read by its last frame and reported at the neighbour's next
                // report.
                let honest = [r[15] - r[8], r[7] - r[0]].map(|s| claim(WHOLE as u32, s));
                let [latest, earlier] = liar.filter(|_| i + 1 == n).unwrap_or(honest);
                let came = (us + REPORT).max(us + PUSH + r[15] + 5_000);
                let age = came - (us + PUSH + r[15]);
                let aged = |c: Claim| Claim { age, ..c };
                feed.report(came, i, s * 4 + b, &[aged(earlier), aged(latest)]);
            }
        }
        let ctx = held(n, (n as f64 + 0.5) * COPY / 0.7, cut);
        let end = (s + 1) * 1_000_000;
        for us in (s * 1_000_000 + 200_000..end).step_by(200_000) {
            feed.read(us, &ctx);
        }
        let reading = feed.read(end, &ctx).reading;
        if s < WARM {
            continue;
        }
        let pays = ((0.7 * 2f64.powf(reading) / COPY) as usize).clamp(1, LINKS);
        if pays > n {
            n = pays;
        } else if (pays as f64) < 0.9 * n as f64 {
            (n, cut) = (pays, true);
        }
        out.push(n);
    }
    out
}

/// What a lying link claims, by name: its latest unit read in a span, the
/// other in 60 ms or as long.
fn claims() -> Vec<(String, [Claim; 2])> {
    let mut out = Vec::new();
    for span in [1_900, 5_000, 20_000, 300_000, 500_000, 3_000_000] {
        let unit = |s| claim(WHOLE as u32, s);
        out.push((format!("{span} us"), [unit(span), unit(60_000)]));
        out.push((format!("both {span} us"), [unit(span); 2]));
    }
    out.push((
        "one released".to_owned(),
        [released(), claim(WHOLE as u32, 60_000)],
    ));
    out.push(("both released".to_owned(), [released(); 2]));
    out
}

#[test]
fn a_lying_link_keeps_the_budgets_copies() {
    // An uplink that pays for half a copy more than the copies.
    for n in [3, 6, 9, 15] {
        let uplink = (n as f64 + 0.5) * COPY / 0.7;
        let interleaved = Link {
            uplink,
            ..Link::default()
        };
        let mut how = vec![
            ("interleaved", interleaved),
            (
                "whole",
                Link {
                    whole: true,
                    ..interleaved
                },
            ),
        ];
        if n < 15 {
            let bucket = BUCKET;
            how.push((
                "a bucket",
                Link {
                    bucket,
                    ..interleaved
                },
            ));
        }
        for (name, link) in how {
            for (lie, units) in claims() {
                let copies = budget(n, link, true, 6, Some(units));
                assert_eq!(copies, vec![n; copies.len()], "{n} copies, {name}, {lie}");
            }
        }
    }
}

#[test]
fn a_budget_in_a_loop_keeps_what_its_uplink_pays_for() {
    for (mbit, n) in [(10, 3), (20, 6), (30, 9), (50, 15)] {
        let uplink = f64::from(mbit) * 125_000.0;
        for (bucket, whole) in [(0.0, false), (0.0, true), (BUCKET, false)] {
            let link = Link {
                uplink,
                bucket,
                whole,
                ..Link::default()
            };
            let copies = budget(n, link, true, 10, None);
            println!("{mbit} Mbit/s, bucket {bucket}, whole {whole}: {copies:?}");
            let most = *copies.iter().max().unwrap();
            assert!(most as f64 * COPY <= 1.25 * uplink, "{copies:?}");
            if bucket > 0.0 && mbit < 50 {
                assert_eq!(copies, vec![n; copies.len()]);
            }
            if bucket == 0.0 {
                assert!(*copies.iter().min().unwrap() + 1 >= n, "{copies:?}");
            }
        }
    }
}

/// The longest run of checks the copies stay over `most`.
fn stays_above(copies: &[usize], most: f64) -> usize {
    copies
        .split(|&n| n as f64 <= most)
        .map(<[usize]>::len)
        .max()
        .unwrap()
}

#[test]
fn a_budget_in_a_queues_loop_comes_down_to_what_its_uplink_pays_for() {
    for (mbit, truth) in [(10, 3), (20, 6), (30, 9), (50, 15)] {
        let uplink = f64::from(mbit) * 125_000.0;
        for (whole, waited) in [(true, true), (true, false), (false, false)] {
            let starts = [((2 * truth).min(LINKS), true), (truth, true), (1, false)];
            for (start, cut) in starts {
                let link = Link {
                    uplink,
                    whole,
                    waited,
                    queues: true,
                    ..Link::default()
                };
                let copies = budget(start, link, cut, 14, None);
                println!("{mbit} Mbit/s, whole {whole}, waited {waited}, from {start}: {copies:?}");
                let most = 1.25 * truth as f64;
                assert!(stays_above(&copies[1..], most) <= 3, "{copies:?}");
                assert!(*copies[4..].iter().min().unwrap() >= 1);
                if start > 1 {
                    let (lo, hi) = (copies[4..].iter().min(), copies[4..].iter().max());
                    assert!(*hi.unwrap() as f64 <= most, "{copies:?}");
                    assert!(2 * lo.unwrap() >= truth, "{copies:?}");
                }
            }
        }
    }
    // Through a cable bucket the bursts read as their peak's until the queue
    // stands.
    for (mbit, n) in [(40, 12), (50, 15), (60, 18)] {
        let uplink = f64::from(mbit) * 125_000.0;
        let link = Link {
            uplink,
            bucket: BUCKET,
            queues: true,
            ..Link::default()
        };
        let copies = budget(n, link, true, 14, None);
        println!("{mbit} Mbit/s, a bucket with its queue, from {n}: {copies:?}");
        assert!(
            stays_above(&copies[1..], 1.25 * uplink / COPY) <= 1,
            "{copies:?}"
        );
    }
}

/// The stream slots of a copy.
const STREAMS: usize = 16;

/// A budget as a node's that the meter drives, in stream slots of one rate: up
/// at once, down where a tenth under, and then cut where it pays for fewer
/// copies, until it has paid for as many as the `viewers` there are for
/// [`CUT_UNBOUND`]. Its window takes the copies it pays for.
#[derive(Clone, Copy, Debug)]
struct Budget {
    slots: usize,
    cut: bool,
    /// The checks in a row that it has bound nothing.
    unbound: i64,
}

impl Budget {
    /// One of so many copies and the half that the hold pays for.
    fn new(copies: usize, cut: bool) -> Self {
        Budget {
            slots: copies * STREAMS + STREAMS / 2,
            cut,
            unbound: 0,
        }
    }

    fn copies(&self) -> usize {
        (self.slots / STREAMS).max(1)
    }

    fn check(&mut self, reading: f64, viewers: usize) {
        let pays = (0.7 * 2f64.powf(reading) / COPY * STREAMS as f64) as usize;
        let pays = pays.max(STREAMS);
        if pays > self.slots || (pays as f64) < 0.9 * self.slots as f64 {
            let paid = self.copies();
            self.slots = pays;
            self.cut |= self.copies() < paid;
        }
        self.unbound = match self.copies() < viewers {
            true => 0,
            false => self.unbound + 1,
        };
        self.cut &= ALLOC_CHECK_INTERVAL * self.unbound < CUT_UNBOUND;
    }
}

/// How neighbours report the units they read.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reports {
    /// Every [`BURST`], each unit.
    Each,
    /// Every 100 ms by PUSH_READ, the latest two units' bytes and spans alone.
    Two,
    None,
}

/// What a budget's checks, a second apart from 3 s on, held and read by a rule
/// from `budget` on, over an uplink that carries `rates` B/s each from a second
/// on, to `viewers`, as many as there are from a second on: bursts of two units
/// a link, all links' at once and their frames interleaved, wait in one queue,
/// of which what is over 100 kB stands unsent; the neighbours report by turns,
/// 20 ms on the way.
fn behind_a_queue(
    rates: &[(i64, f64)],
    viewers: &[(i64, usize)],
    mut budget: Budget,
    rule: UnitRule,
    reports: Reports,
) -> Vec<(Budget, f64)> {
    let mut feed = Feed::new(LINKS);
    for k in 0..LINKS {
        feed.probe(0, k, 30_000);
    }
    let rate = |t: f64| rates.iter().rfind(|r| t >= r.0 as f64).unwrap().1;
    let there = |s: i64| viewers.iter().rfind(|v| s >= v.0).unwrap().1;
    let mut present = LINKS;
    let mut free = 0.0f64;
    let mut read: Vec<Vec<UnitReport>> = vec![Vec::new(); LINKS];
    let mut out = Vec::new();
    for k in 0..24 * 4 {
        let us = k * BURST;
        let now = there(k / 4);
        for i in now.min(present)..now.max(present) {
            feed.present(us, i, now > present);
        }
        present = now;
        let n = budget.copies().min(present);
        let begun = (us + PUSH) as f64 / 1e6;
        let mut t = free.max(begun);
        for i in 0..present {
            feed.probe(us + PUSH, i, 30_000 + ((t - begun) * 1e6) as i64);
        }
        let mut reads = vec![[0; 16]; n];
        for (i, _) in reads.iter().enumerate() {
            feed.burst(us + PUSH, i, 2 * WHOLE, k, 2);
        }
        for j in 0..16 {
            for r in &mut reads {
                let frame = if j % 8 == 0 { FIRST_FRAME } else { FRAME };
                t += frame as f64 / rate(t);
                r[j] = ((t + 0.015) * 1e6) as i64;
            }
        }
        free = t;
        for (i, r) in reads.iter().enumerate() {
            read[i].extend((0..2).map(|u| UnitReport {
                unit: (k * IDS) as u32 + u as u32,
                first_us: r[8 * u],
                last_us: r[8 * u + 7],
                bytes: WHOLE as u32,
                frames: Vec::new(),
            }));
        }
        for at in (us..us + BURST).step_by(10_000) {
            let t = at as f64 / 1e6;
            let queued = (free - t).max(0.0) * rate(t);
            feed.unsent(at + 100, 0, (queued - 100_000.0).max(0.0) as u64);
        }
        for (i, read) in read.iter_mut().enumerate() {
            let push_read = reports == Reports::Two;
            let every = if push_read { 100_000 } else { BURST };
            let phase = i as i64 * 53_000 + 11_000;
            let grid = (us..us + BURST).step_by(1_000);
            for at in grid.filter(|at| (at - phase) % every == 0) {
                let mut units: Vec<_> = read.extract_if(.., |u| u.last_us <= at).collect();
                let (mut from_us, mut to_us) = (at - BURST, at);
                if push_read {
                    (from_us, to_us) = (0, 0);
                    units.drain(..units.len().saturating_sub(2));
                    for u in &mut units {
                        (u.first_us, u.last_us) = (0, u.last_us - u.first_us);
                    }
                }
                let report = Report {
                    bytes: 0,
                    from_us,
                    to_us,
                    units,
                };
                if reports != Reports::None {
                    feed.push(at + 20_000, Event::Report(i, report));
                }
            }
        }
        if k % 4 != 3 || k < 4 * WARM - 1 {
            continue;
        }
        let n = budget.copies();
        let ctx = held(n, (n as f64 + 0.5) * COPY / 0.7, budget.cut);
        let reading = feed.by(us + BURST, &ctx, rule).reading;
        budget.check(reading, present);
        out.push((budget, 2f64.powf(reading)));
    }
    out
}

/// A Mbit/s, in B/s.
const MBIT: f64 = 125_000.0;
/// Viewers that all take what the budget pays for.
const ALL: [(i64, usize); 1] = [(0, LINKS)];

#[test]
fn a_queue_that_drains_after_a_cut_reads_no_lower_than_the_uplink() {
    // The uplink steps down at 10 s: the units of the bursts of before the cut
    // are read after it, slower by the cut copies' share of the uplink, and
    // stand for the second they were taken in.
    for (from, to, n) in [
        (24.0, 15.0, 7),
        (30.0, 20.0, 9),
        (40.0, 20.0, 12),
        (40.0, 10.0, 12),
        (24.0, 8.0, 7),
    ] {
        let rates = [(0, from * MBIT), (10, to * MBIT)];
        let pays = (0.7 * to * MBIT / COPY) as usize;
        for (rule, reports) in [
            (UnitRule::Window, Reports::Each),
            (UnitRule::Window, Reports::Two),
            (UnitRule::Latest, Reports::Each),
        ] {
            let got = behind_a_queue(&rates, &ALL, Budget::new(n, true), rule, reports);
            let read = |r: &f64| (r / MBIT * 10.0).round() / 10.0;
            let of = got.into_iter().map(|(b, r)| (b.copies(), r));
            let (copies, reads): (Vec<usize>, Vec<f64>) = of.unzip();
            println!(
                "{from} to {to}, {rule:?}: {copies:?}, {:?}",
                reads.iter().map(read).collect::<Vec<_>>()
            );
            // Checks at 3 s to 10 s before it, then from 11 s on.
            assert!(copies[..8].iter().all(|&c| c == n), "{copies:?}");
            // E is over the frames past each link's first, a thousandth under
            // the uplink, and dl what the links took whole 10 ms steps apart.
            for r in &reads[8..] {
                assert!(*r > 0.98 * to * MBIT, "{rule:?}: {reads:?}");
            }
            assert!(copies[8..].iter().all(|&c| c >= pays), "{copies:?}");
            assert!(copies[11..].iter().all(|&c| c == pays), "{copies:?}");
        }
    }
}

/// The copies of a budget's checks behind a queue and whether it is cut at
/// them, by what its neighbours report: `mbit` its uplink's rates from a second
/// on.
fn copies_behind_a_queue(
    mbit: &[(i64, f64)],
    viewers: &[(i64, usize)],
    budget: Budget,
) -> Vec<(Reports, Vec<usize>, Vec<bool>)> {
    let rates: Vec<_> = mbit.iter().map(|&(s, m)| (s, m * MBIT)).collect();
    let of = |reports| {
        let got = behind_a_queue(&rates, viewers, budget, UnitRule::Window, reports);
        let (copies, cut): (Vec<_>, Vec<_>) =
            got.into_iter().map(|(b, _)| (b.copies(), b.cut)).unzip();
        println!("{mbit:?}, {viewers:?}, {budget:?}, {reports:?}: {copies:?}");
        (reports, copies, cut)
    };
    [Reports::Each, Reports::Two, Reports::None].map(of).into()
}

/// The check that ends second `s`.
fn check_at(s: i64) -> usize {
    (s - WARM) as usize
}

#[test]
fn a_budget_grows_with_its_audience_on_a_fast_uplink() {
    // A few viewers of what pays for 30 copies, and 20 from 8 s on. The budget
    // is uncut, or cut to more than the few take or to just what they do.
    for (few, start) in [
        (3, Budget::new(1, false)),
        (3, Budget::new(3, false)),
        (3, Budget::new(4, true)),
        (3, Budget::new(8, true)),
        (1, Budget::new(1, true)),
        (3, Budget::new(3, true)),
        (6, Budget::new(6, true)),
    ] {
        let viewers = [(0, few), (8, 20)];
        for (reports, copies, _) in copies_behind_a_queue(&[(0, 100.0)], &viewers, start) {
            assert!(copies.is_sorted(), "{reports:?}: {copies:?}");
            // What the few carry pays for more than they take, and six seconds
            // after the others came the budget does for all 20.
            assert!(copies[check_at(8)] > few, "{reports:?}: {copies:?}");
            assert!(copies[check_at(13)] >= 20, "{reports:?}: {copies:?}");
        }
    }
}

#[test]
fn a_budget_keeps_what_it_paid_for_while_its_audience_is_away() {
    // Of twelve viewers some stay from 9 s on, or none, and twelve are there
    // again at 16 s.
    for stay in [0, 1, 2, 6] {
        let viewers = [(0, 12), (9, stay), (16, 12)];
        for start in [Budget::new(1, false), Budget::new(12, true)] {
            for (reports, copies, _) in copies_behind_a_queue(&[(0, 100.0)], &viewers, start) {
                let since = &copies[check_at(9)..];
                assert!(since[0] >= 12, "{reports:?}: {copies:?}");
                assert!(since.is_sorted(), "{reports:?}: {copies:?}");
            }
        }
    }
}

#[test]
fn a_budget_comes_down_with_its_uplink_whoever_takes_its_copies() {
    // 40 Mbit/s, which pay for 12 copies, are 20 Mbit/s from 10 s on, which pay
    // for 6, for 20 viewers, the budget cut or not, or for 2 from 7 s on, whom
    // they cost little, and 20 again from 15 s on.
    let halves = [(0, 40.0), (10, 20.0)];
    let (pays, carries) = (0.7 * 20.0 * MBIT / COPY, 20.0 * MBIT / TOOK);
    // Read by units it comes to what pays; by a queue alone, to what is
    // carried at the most.
    let comes = |reports, copies: &[usize]| {
        let read = |c: &usize| *c == pays as usize;
        let queued = |c: &usize| (pays as usize - 1..=carries as usize).contains(c);
        match reports {
            Reports::None => assert!(copies.iter().all(queued), "{copies:?}"),
            _ => assert!(copies.iter().all(read), "{reports:?}: {copies:?}"),
        }
    };
    let all = [(0, 20)];
    for start in [Budget::new(12, true), Budget::new(12, false)] {
        for (reports, copies, cut) in copies_behind_a_queue(&halves, &all, start) {
            comes(reports, &copies[check_at(13)..]);
            // Of which the 20 take all it pays for, so it stays cut.
            assert!(
                cut[check_at(13)..].iter().all(|&c| c),
                "{reports:?}: {cut:?}"
            );
        }
    }
    // For as many viewers as it pays for, 6 on 20 Mbit/s, it is cut no longer.
    // Read by units it pays for no more as 20 come, and with none, it does for
    // a few seconds, till their queue says it.
    let come = [(0, 6), (8, 20)];
    for (reports, copies, _) in copies_behind_a_queue(&[(0, 20.0)], &come, Budget::new(6, true)) {
        let came = &copies[check_at(8)..check_at(13)];
        let over = came.iter().any(|&c| c as f64 > carries);
        assert_eq!(over, reports == Reports::None, "{copies:?}");
        comes(reports, &copies[check_at(13)..]);
    }
    let away = [(0, 20), (7, 2), (15, 20)];
    for (reports, copies, _) in copies_behind_a_queue(&halves, &away, Budget::new(12, true)) {
        // The units of the two who stay say it at once. With none, what was
        // paid for stays until the others are back and their queue stands.
        let there = copies[check_at(14)] as f64;
        assert_eq!(there > carries, reports == Reports::None, "{copies:?}");
        comes(reports, &copies[check_at(19)..]);
    }
}
