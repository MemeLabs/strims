// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The uplink meter's state: over random streams its inputs are the
//! tokenizer's raw fields, with the units the node pushed in the share's second
//! in place of the two reported last; a unit's second is the node's, whatever
//! its neighbour reports of when; links come, go and come back as new ones; and
//! whatever is observed, a reading is a number.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

mod uplink_streams;

use strims_base::time::{Duration, Time};
use strims_ppspp::looped_meter::{STEP, Tokenizer};
use strims_ppspp::meter_obs::{Class, Ctx, Obs, Report, Role, UnitReport};
use strims_ppspp::swarm_controller::legacy::scheduler_peer::push::seed::ALLOC_UTILIZATION;
use strims_ppspp::uplink_meter::UplinkMeter;
use strims_ppspp::uplink_meter::program::{Inputs, LINKS, Link, UNITS, Unit, UnitRule, read};
use strims_ppspp::uplink_meter::windows::Windows;
use uplink_streams::{
    BURST, Claim, Draw, Event, FIRST, Feed, IDS, PUSH, REPORT, Steady, UNIT, at, claim, held, lg2,
    report,
};

fn ctx() -> Ctx {
    held(1, 655_360.0, true)
}

// ---- Parity with the tokenizer ----

/// A unit pushed on a link, as the state should hold it: the step its last
/// bytes were taken in and the last report of it.
#[derive(Clone, Copy)]
struct Seen {
    id: u32,
    taken: i64,
    read: Option<Unit>,
}

/// A link of a random stream: the state's by its id, the tokenizer's by a slot
/// a neighbour of it, since the tokenizer's rejoin keeps what the state's
/// doesn't.
struct Mirror {
    id: usize,
    there: bool,
    present: bool,
    neighbours: usize,
    units: Vec<Seen>,
    latest: [Unit; 2],
    nonces: Vec<u32>,
}

impl Mirror {
    /// Forgets the units, at a change of the neighbour.
    fn clear(&mut self) {
        self.units.clear();
        self.latest = [Unit::default(); 2];
    }

    /// The units taken in the second to step `last` that were reported.
    fn second(&self, last: i64) -> [Unit; UNITS] {
        let mut out = [Unit::default(); UNITS];
        let taken = self.units.iter().rev();
        let taken = taken.filter(|u| (last - 99..=last).contains(&u.taken));
        for (slot, u) in out.iter_mut().zip(taken.filter_map(|u| u.read)) {
            *slot = u;
        }
        out
    }
}

/// The neighbours a link of a random stream may have.
const NEIGHBOURS: usize = 6;

/// A random stream's two readers of it, and what its links should hold.
struct Pair {
    windows: Windows,
    tokenizer: Tokenizer,
    links: Vec<Mirror>,
    now: Time,
    head: i64,
    /// Readings compared, and of them units of the second's, units of the two
    /// latest that aren't, units of the second's reported again, and links a
    /// departure or removal had cleared.
    compared: [usize; 5],
}

fn step(t: Time) -> i64 {
    t.unix_nanos().div_euclid(STEP.as_nanos())
}

impl Pair {
    fn new(d: &mut Draw) -> Self {
        let n = if d.chance(0.1) {
            24 + d.below(8)
        } else {
            1 + d.below(5)
        } as usize;
        let mut windows = Windows::new();
        let mut present = vec![false; n * NEIGHBOURS];
        let links: Vec<Mirror> = (0..n)
            .map(|i| Mirror {
                id: 3 + 5 * i,
                there: true,
                present: d.chance(0.6),
                neighbours: 0,
                units: Vec::new(),
                latest: [Unit::default(); 2],
                nonces: Vec::new(),
            })
            .collect();
        for (i, l) in links.iter().enumerate() {
            present[i * NEIGHBOURS] = l.present;
        }
        // Added in any order.
        for l in links.iter().rev() {
            windows.add(l.id, l.present);
        }
        Pair {
            windows,
            tokenizer: Tokenizer::new(&present),
            links,
            now: at(d.below(50_000) as i64),
            head: i64::MIN,
            compared: [0; 5],
        }
    }

    /// The tokenizer's slot of link `i`, or one it hasn't.
    fn slot(&self, i: usize) -> usize {
        let l = &self.links[i];
        if l.there {
            i * NEIGHBOURS + l.neighbours
        } else {
            usize::MAX
        }
    }

    /// Feeds both readers an observation of link `i`, made by `obs` of a
    /// reader's index for it.
    fn observe(&mut self, i: usize, obs: impl Fn(usize) -> Obs<'static>) {
        self.head = self.head.max(step(self.now));
        self.windows.observe(self.now, &obs(self.links[i].id));
        self.tokenizer.observe(self.now, &obs(self.slot(i)));
    }

    fn report(&mut self, i: usize, report: &Report) {
        self.head = self.head.max(step(self.now));
        let link = self.links[i].id;
        self.windows
            .observe(self.now, &Obs::Report { link, report });
        let link = self.slot(i);
        self.tokenizer
            .observe(self.now, &Obs::Report { link, report });
        if !self.links[i].there {
            return;
        }
        let l = &mut self.links[i];
        for u in &report.units {
            let unit = Unit {
                bytes: f64::from(u.bytes),
                read_span: u.last_us.saturating_sub(u.first_us) as f64 / 1e6,
            };
            l.latest = [unit, l.latest[0]];
        }
        // Of a long report the last UNITS.
        let skip = report.units.len().saturating_sub(UNITS);
        for u in &report.units[skip..] {
            if let Some(s) = l.units.iter_mut().rev().find(|s| s.id == u.unit) {
                self.compared[3] += usize::from(s.read.is_some());
                s.read = Some(Unit {
                    bytes: f64::from(u.bytes),
                    read_span: u.last_us.saturating_sub(u.first_us) as f64 / 1e6,
                });
            }
        }
    }

    /// Link `i` takes `bytes` of `class`, of `unit` if any.
    fn take(&mut self, i: usize, bytes: u64, class: Class, unit: Option<u32>) {
        self.observe(i, |link| Obs::Taken {
            link,
            bytes,
            class,
            unit,
        });
        let (head, l) = (self.head, &mut self.links[i]);
        let (Some(id), Class::Push, true) = (unit, class, l.there) else {
            return;
        };
        // A unit not taken in the last second is another.
        match l.units.iter_mut().rev().find(|s| s.id == id) {
            Some(s) if s.taken >= head - 100 => s.taken = head,
            _ => l.units.push(Seen {
                id,
                taken: head,
                read: None,
            }),
        }
    }

    /// The neighbour of link `i` leaves or joins.
    fn toggle(&mut self, i: usize) {
        let present = !self.links[i].present;
        if !self.links[i].there || (!present && self.links[i].neighbours + 1 == NEIGHBOURS) {
            return;
        }
        self.observe(i, |link| Obs::Present { link, present });
        let l = &mut self.links[i];
        l.present = present;
        l.clear();
        if !present {
            l.neighbours += 1;
            l.nonces.clear();
        }
    }

    /// Link `i` is forgotten, or added.
    fn remove_or_add(&mut self, i: usize, d: &mut Draw) {
        if self.links[i].there {
            if self.links[i].neighbours + 1 == NEIGHBOURS {
                return;
            }
            self.head = self.head.max(step(self.now));
            // The tokenizer's link keeps a level past its neighbour's end.
            let (now, link) = (self.now, self.slot(i));
            self.tokenizer.observe(now, &Obs::Unsent { link, bytes: 0 });
            let present = false;
            self.tokenizer.observe(now, &Obs::Present { link, present });
            self.windows.remove(now, self.links[i].id);
            let l = &mut self.links[i];
            (l.there, l.present) = (false, false);
            l.neighbours += 1;
            l.clear();
            l.nonces.clear();
        } else {
            let present = d.chance(0.5);
            // Both open their rows up to now.
            self.observe(i, |link| Obs::Probe { link, nonce: 0 });
            self.windows.add(self.links[i].id, present);
            let l = &mut self.links[i];
            (l.there, l.present) = (true, present);
            if present {
                let link = self.slot(i);
                self.tokenizer
                    .observe(self.now, &Obs::Present { link, present });
            }
        }
    }

    /// Compares a reading of both readers.
    fn compare(&mut self, d: &mut Draw) {
        self.head = self.head.max(step(self.now));
        let ctx = Ctx {
            role: Role::Seed,
            cut: d.chance(0.5),
            copies: d.below(30) as usize,
            copy_rate: d.range(0.0, 1e6),
            alloc: ALLOC_UTILIZATION,
            elapsed: Duration::SECOND,
        };
        let mut want = Inputs::default();
        want.set(&self.tokenizer.tokens(self.now, &ctx));
        assert_eq!(want.rule, UnitRule::Latest);
        let mut got = Inputs::default();
        self.windows
            .inputs(self.now, &ctx, UnitRule::Latest, &mut got);
        assert_eq!(got, want);
        assert_eq!(read(&got).to_bits(), read(&want).to_bits());

        // And by the other rule the same but for the units.
        let mut other = Inputs::default();
        self.windows
            .inputs(self.now, &ctx, UnitRule::Window, &mut other);
        let mut left: Vec<&Mirror> = self.links.iter().filter(|l| l.present).collect();
        left.sort_by_key(|l| l.id);
        let last = self.head - 1;
        // The inputs name no link: each is one of the links' whose two latest
        // units the other rule's reading held in its place.
        assert_eq!(other.links.len(), want.links.len());
        assert_eq!(other.links.len(), left.len().min(LINKS));
        for (o, w) in other.links.iter_mut().zip(&want.links) {
            let of = left
                .iter()
                .position(|l| w.units[..2] == l.latest && l.second(last) == o.units);
            let of = left.remove(of.unwrap());
            self.compared[1] += o.units.iter().filter(|u| **u != Unit::default()).count();
            self.compared[2] += w.units[..2]
                .iter()
                .filter(|u| **u != Unit::default() && !o.units.contains(u))
                .count();
            self.compared[4] += usize::from(of.neighbours > 0);
            o.units = w.units;
        }
        other.rule = UnitRule::Latest;
        assert_eq!(other, want);
        self.compared[0] += 1;
    }

    fn run(&mut self, d: &mut Draw, events: usize) {
        for k in 0..events {
            let dt = match d.below(40) {
                0 => 1_000_000 + d.below(2_500_000) as i64,
                1 if d.chance(0.2) => 11_000_000,
                2 => -(d.below(20_000) as i64),
                3..=12 => 10_000 * d.below(12) as i64,
                13..=20 => 0,
                _ => d.below(60_000) as i64,
            };
            self.now += Duration::from_micros(dt);
            let i = d.below(self.links.len() as u64) as usize;
            match d.below(32) {
                0 | 1 => self.toggle(i),
                2 if d.chance(0.4) => self.remove_or_add(i, d),
                3..=12 => {
                    let bytes = d.pick(&[9, 163, 4_113, 33_083, 1 << 40]);
                    let class = d.pick(&[
                        Class::Push,
                        Class::Push,
                        Class::Push,
                        Class::Push,
                        Class::Push,
                        Class::Answer,
                        Class::Control,
                        Class::Probe,
                        Class::Pad,
                    ]);
                    let unit = d.chance(0.9).then_some(d.below(4) as u32);
                    self.take(i, bytes, class, unit);
                }
                13..=15 => {
                    let bytes = d.pick(&[0, 0, 1, 20_000, 1 << 30]);
                    self.observe(i, |link| Obs::Unsent { link, bytes });
                }
                16..=18 => {
                    let nonce = k as u32;
                    self.links[i].nonces.push(nonce);
                    self.observe(i, |link| Obs::Probe { link, nonce });
                }
                19..=21 => {
                    let nonces = &self.links[i].nonces;
                    let nonce = if nonces.is_empty() || d.chance(0.1) {
                        u32::MAX
                    } else {
                        d.pick(nonces)
                    };
                    self.observe(i, |link| Obs::Echo { link, nonce });
                }
                22..=27 => {
                    let r = random_report(d, 0);
                    self.report(i, &r);
                }
                28 => {
                    let bytes = d.below(50_000);
                    let began = self.now;
                    self.observe(i, |link| Obs::Wrote { link, bytes, began });
                    self.observe(i, |link| Obs::Dropped { link, bytes });
                }
                29 => {
                    // No reader has this link.
                    let (windows, now) = (&mut self.windows, self.now);
                    windows.observe(now, &Obs::Unsent { link: 4, bytes: 7 });
                    self.head = self.head.max(step(now));
                    let link = usize::MAX;
                    self.tokenizer.observe(now, &Obs::Unsent { link, bytes: 7 });
                }
                _ => {}
            }
            if d.chance(0.1) {
                self.compare(d);
            }
        }
        self.compare(d);
    }
}

/// A neighbour's report, its numbers of any kind, of units from `from` on.
fn random_report(d: &mut Draw, from: u32) -> Report {
    let to_us = d.pick(&[0, 5_000_000_000, i64::MAX, i64::MIN]);
    let n = if d.chance(0.05) { 60 } else { d.below(4) };
    Report {
        units: (0..n)
            .map(|_| {
                let last_us = match d.below(8) {
                    0 => i64::MIN,
                    1 => i64::MAX,
                    _ => to_us.saturating_sub(d.below(1_500_000) as i64),
                };
                let span = d.pick(&[0, 200, 69_100, 300_000, -5, i64::MAX, i64::MIN]);
                UnitReport {
                    unit: from + d.pick(&[0, 1, 2, 3, 4, 60, u32::MAX - from]),
                    first_us: last_us.saturating_sub(span),
                    last_us,
                    bytes: d.pick(&[0, 100, UNIT, u32::MAX]) / d.pick(&[1, 1, 2]),
                    frames: Vec::new(),
                }
            })
            .collect(),
        bytes: d.next(),
        from_us: d.next() as i64,
        to_us,
    }
}

#[test]
fn the_inputs_are_the_tokenizers_fields_but_for_the_units() {
    let mut compared = [0; 5];
    for seed in 0..1_200 {
        let mut d = Draw(seed);
        let mut pair = Pair::new(&mut d);
        pair.run(&mut d, 60);
        for (c, p) in compared.iter_mut().zip(pair.compared) {
            *c += p;
        }
    }
    let [readings, window, aged, again, rejoined] = compared;
    println!(
        "{readings} readings, {window} units of the second, {aged} of the two latest that aren't, \
         {again} reported again, {rejoined} links' of a second neighbour or a later one"
    );
    assert!(compared.iter().all(|&c| c > 500), "{compared:?}");
}

// ---- The units a reading takes ----

/// The bounds the program should make of `claims`, a link of `share` of the
/// pushed bytes, by its docs: the units in the order it took them.
fn bounds(claims: &[Claim], share: f64) -> (f64, f64) {
    let parts: Vec<(f64, f64)> = claims
        .iter()
        .map(|c| (f64::from(c.bytes) - FIRST, c.span as f64 / 1e6))
        .collect();
    let newest = parts.iter().rev().take(2);
    let lo = newest.map(|(b, s)| lg2(b / s)).fold(f64::MIN, f64::max);
    let sums = parts.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
    (lo, lo.max(lg2(sums.0 / sums.1 / share)))
}

/// The units a reading takes of its busiest link.
fn taken(inputs: &Inputs) -> Vec<Unit> {
    let units = inputs.links[0].units;
    units.into_iter().filter(|u| u.bytes > 0.0).collect()
}

/// Three links alike, as `links` of the same stream does.
const PUSHES: [u64; 3] = [8 * UNIT as u64; 3];

#[test]
fn a_reading_takes_every_unit_of_the_shares_second() {
    // Each of three links reports two units of its burst's five, the first
    // read at twice the second's rate, and every fourth one all.
    let steady = Steady {
        units: 5,
        ..Steady::new(&PUSHES)
    };
    let of = |k: i64| {
        let two = [claim(UNIT, 35_000), claim(UNIT, 69_000)];
        let more = [50_000, 60_000, 80_000].map(|s| claim(UNIT, s));
        let n = if k % 4 == 1 { 3 } else { 0 };
        [&two[..], &more[..n]].concat()
    };
    let ctx = held(1, 600_000.0, true);
    let (_, mut feed) = steady.read(4, &ctx, &mut |_, k| of(k));
    let got = feed.inputs(4_000_000, &ctx, UnitRule::Window);
    // The last four reports', the latest first.
    let want: Vec<f64> = (12..16)
        .flat_map(of)
        .rev()
        .map(|c| c.span as f64 / 1e6)
        .collect();
    let spans: Vec<f64> = taken(&got).iter().map(|u| u.read_span).collect();
    assert_eq!(spans, want);
    assert_eq!(want.len(), 11);
    // The level is of their bounds, `lo` of the two newest and `E` of all: one
    // over 1/3 of the bytes, alike on the three.
    let claims: Vec<Claim> = (12..16).flat_map(of).collect();
    let took = PUSHES[0] as f64;
    let (lo, hi) = bounds(&claims, (1.0 + took) / (1.0 + 3.0 * took));
    let t = feed.by(4_000_000, &ctx, UnitRule::Window);
    assert!((t.level.unwrap() - hi).abs() < 1e-6, "{t:?} {hi}");
    assert!(lo < hi);
    // The two latest alone read another.
    let two = feed.by(4_000_000, &ctx, UnitRule::Latest);
    assert!((two.level.unwrap() - hi).abs() > 0.05, "{two:?} {hi}");
}

/// The bounds of a lone link and of one of two alike, whose bursts are of as
/// many units as `claims`, reported so, the oldest first, and the level their
/// readings read.
fn levels(claims: &[Claim]) -> Vec<(f64, f64, f64)> {
    let of = |push: &[u64]| {
        let steady = Steady {
            units: claims.len() as u64,
            ..Steady::new(push)
        };
        let ctx = held(1, 600_000.0, true);
        let (traces, _) = steady.read(3, &ctx, &mut |_, _| claims.to_vec());
        let took = PUSHES[0] as f64;
        let share = (1.0 + took) / (1.0 + push.len() as f64 * took);
        let (lo, hi) = bounds(claims, share);
        (lo, hi, traces.last().unwrap().level.unwrap())
    };
    [&PUSHES[..1], &PUSHES[..2]].map(of).to_vec()
}

#[test]
fn the_lower_bound_is_the_faster_of_the_two_newest_units() {
    // Of eight units a burst, so 32 in the second, the two newest are read in
    // 45 and 40 ms and the others in 200, but for one of the eight read in 20,
    // at each place (from the newest on), and none. E is under `lo` wherever it
    // is, so `lo` is what a lone link and two alike read.
    for place in 0..=8 {
        let span = |i: usize| match 7 - i {
            from if from == place => 20_000,
            0 => 45_000,
            1 => 40_000,
            _ => 200_000,
        };
        let claims: Vec<Claim> = (0..8).map(|i| claim(UNIT, span(i))).collect();
        // In its place the fast one is the `lo`, and an older one changes none.
        let want = lg2(28_771.0 / if place < 2 { 0.02 } else { 0.04 });
        for (lo, hi, level) in levels(&claims) {
            assert!((lo - want).abs() < 1e-9 && lo == hi, "{place}: {lo} {hi}");
            assert!((level - want).abs() < 1e-6, "{place}: {level} {want}");
        }
    }
}

#[test]
fn older_units_of_compressed_spans_raise_no_lower_bound() {
    // The two newest units of a burst of four are read in 60 ms and the two
    // before them three times as fast. Alone a link reads E, the rate over all
    // of them: not the fast ones', nor that of the two newest, a third slower.
    let claims = [20_000, 20_000, 60_000, 60_000].map(|s| claim(UNIT, s));
    let (two, e) = (lg2(28_771.0 / 0.06), lg2(4.0 * 28_771.0 / 0.16));
    let (lo, hi, level) = levels(&claims)[0];
    assert!((lo - two).abs() < 1e-9 && (hi - e).abs() < 1e-9);
    assert!((level - e).abs() < 1e-6, "{level} {e}");
    assert!(level < lg2(28_771.0 / 0.02) - 0.5 && level > two + 0.5);
}

/// The spans of the units a reading at `us` by `rule` takes, of what is
/// observed to `us` itself.
fn spans(feed: &mut Feed, us: i64, rule: UnitRule) -> Vec<f64> {
    feed.run(us + 1);
    let inputs = feed.inputs(us, &ctx(), rule);
    taken(&inputs).iter().map(|u| u.read_span).collect()
}

#[test]
fn a_unit_counts_for_the_second_after_its_last_take() {
    // Units taken at the edges of the second to 2.00 s, whole or in two parts,
    // and reported at once.
    let mut feed = Feed::new(1);
    for (i, takes) in [
        &[999_999][..],
        &[1_000_000],
        &[500_000, 1_019_999],
        &[1_500_000, 2_000_000],
        &[1_999_999],
        &[2_000_000],
    ]
    .into_iter()
    .enumerate()
    {
        for &us in takes {
            feed.taken(us, 0, 10_000, 0, i as i64);
        }
        let unit = Claim {
            unit: i as i64,
            ..claim(UNIT, 10_000 * (i as i64 + 1))
        };
        feed.report(2_000_000, 0, 0, &[unit]);
    }
    // In the order of their first takes, the latest first.
    let window = |feed: &mut Feed, us| spans(feed, us, UnitRule::Window);
    assert_eq!(window(&mut feed, 2_000_000), [0.05, 0.02, 0.03]);
    assert_eq!(window(&mut feed, 2_009_000), [0.05, 0.02, 0.03]);
    assert_eq!(window(&mut feed, 2_010_000), [0.06, 0.05, 0.04, 0.03]);
    assert_eq!(window(&mut feed, 2_020_000), [0.06, 0.05, 0.04]);
    assert_eq!(window(&mut feed, 2_999_000), [0.06, 0.05, 0.04]);
    assert_eq!(window(&mut feed, 3_000_000), [0.06, 0.04]);
    assert_eq!(window(&mut feed, 3_010_000), [0.0; 0]);
    // The two reported last, whatever their age.
    let latest = spans(&mut feed, 3_010_000, UnitRule::Latest);
    assert_eq!(latest, [0.06, 0.05]);
}

#[test]
fn a_unit_reported_late_counts_for_what_is_left_of_its_second() {
    // Taken at 1.005 s and reported 0.2 to 1.2 s later: from then till 2.010 s.
    for late in [200_000, 900_000, 1_004_000, 1_200_000] {
        let mut feed = Feed::new(1);
        feed.taken(1_005_000, 0, 100_000, 0, 0);
        feed.report(1_005_000 + late, 0, 0, &[claim(UNIT, 50_000)]);
        for us in (1_010_000..2_500_000).step_by(10_000) {
            let counts = us >= 1_005_000 + late && us <= 2_000_000;
            let got = spans(&mut feed, us, UnitRule::Window);
            assert_eq!(!got.is_empty(), counts, "{late} at {us}");
        }
    }
}

#[test]
fn what_a_neighbour_says_of_when_moves_nothing() {
    // The same units, dated by a clock, as old as it likes, and by none (a
    // PUSH_READ brings the spans).
    let mut d = Draw(11);
    let mut feeds = [Feed::new(2), Feed::new(2), Feed::new(2)];
    for k in 0..40 {
        for link in 0..2 {
            for f in &mut feeds {
                f.burst(k * BURST + PUSH, link, u64::from(2 * UNIT), k, 2);
            }
            let span = d.range(20_000.0, 90_000.0) as i64;
            let late = d.pick(&[0, 100_000, 600_000]);
            let units = [claim(UNIT, span), claim(UNIT, span + 3_000)];
            let old = units.map(|c| Claim {
                age: d.pick(&[-500_000, 30_000, 5_000_000, 3_600_000_000]),
                ..c
            });
            let us = k * BURST + REPORT + late;
            feeds[0].report(us, link, k, &units);
            feeds[1].report(us, link, k, &old);
            let units = (0..2).map(|i| UnitReport {
                unit: (k * IDS + i) as u32,
                first_us: 0,
                last_us: span + 3_000 * i,
                bytes: UNIT,
                frames: Vec::new(),
            });
            let units = units.collect();
            let report = Report {
                units,
                ..Report::default()
            };
            feeds[2].push(us, Event::Report(link, report));
        }
    }
    let mut seen = 0;
    for us in (1_000_000..10_000_000).step_by(70_000) {
        let [a, b, c] = feeds
            .each_mut()
            .map(|f| f.inputs(us, &ctx(), UnitRule::Window));
        assert_eq!(a, c, "{us}");
        assert_eq!(a.links, b.links, "{us}");
        seen += taken(&a).len();
    }
    assert!(seen > 300, "{seen}");
}

#[test]
fn a_report_of_a_unit_the_link_did_not_take_is_ignored() {
    // Link 0 takes units 0 and 1, unit 2 for an answer and bytes of no unit;
    // link 1 takes unit 3.
    let mut feed = Feed::new(2);
    for (link, i, class) in [
        (0, 0, Class::Push),
        (0, 1, Class::Push),
        (0, 2, Class::Answer),
        (1, 3, Class::Push),
    ] {
        feed.push(
            1_000_000,
            Event::Obs(Obs::Taken {
                link,
                bytes: 33_083,
                class,
                unit: Some(i),
            }),
        );
    }
    feed.push(
        1_000_000,
        Event::Obs(Obs::Taken {
            link: 0,
            bytes: 100_000,
            class: Class::Push,
            unit: None,
        }),
    );
    let of = |unit, span| Claim {
        unit,
        ..claim(UNIT, span)
    };
    feed.report(1_200_000, 0, 0, &[of(0, 10_000)]);
    // Each by its own place.
    for (place, span) in [(2, 20_000), (3, 30_000), (4, 40_000), (77, 50_000)] {
        feed.report(1_200_000, 0, 0, &[of(place, span)]);
    }
    feed.report(1_200_000, 0, 0, &[of(1, 60_000)]);
    assert_eq!(spans(&mut feed, 1_300_000, UnitRule::Window), [0.06, 0.01]);
    assert_eq!(spans(&mut feed, 1_300_000, UnitRule::Latest), [0.06, 0.05]);
    // A report that came before the unit was taken is of none.
    feed.report(1_310_000, 0, 1, &[of(0, 70_000)]);
    feed.taken(1_320_000, 0, 33_083, 1, 0);
    assert_eq!(spans(&mut feed, 1_400_000, UnitRule::Window), [0.06, 0.01]);
}

#[test]
fn a_unit_reported_again_counts_once_as_it_was_reported_last() {
    // Each report has its burst's two units and, as PUSH_READ's may, the one
    // before, with another span.
    let mut feed = Feed::new(1);
    for k in 0..8 {
        feed.burst(k * BURST + PUSH, 0, u64::from(2 * UNIT), k, 2);
        let before = Claim {
            unit: 1 - IDS,
            ..claim(UNIT, 90_000)
        };
        let first = Claim {
            unit: -1,
            ..claim(UNIT, 40_000)
        };
        let second = Claim {
            unit: -1,
            ..claim(UNIT, 50_000)
        };
        feed.report(k * BURST + REPORT, 0, k, &[before, first, second]);
        // And the second unit twice in a report.
        let again = Claim {
            unit: 1,
            ..claim(UNIT, 60_000)
        };
        feed.report(
            k * BURST + REPORT + 1,
            0,
            k,
            &[Claim {
                span: 55_000,
                ..again
            }],
        );
        feed.report(
            k * BURST + REPORT + 2,
            0,
            k,
            &[again, Claim { unit: 0, ..again }],
        );
    }
    let mut want = vec![0.06, 0.04];
    want.extend([0.09, 0.04].repeat(3));
    assert_eq!(spans(&mut feed, 2_000_000, UnitRule::Window), want);
}

#[test]
fn a_unit_pushed_again_is_taken_then_and_after_a_second_another() {
    // Unit 0 is pushed at 0.5 s and 1.4 s, and again at 2.6 s.
    let mut feed = Feed::new(1);
    let unit = |span| [claim(UNIT, span)];
    feed.taken(500_000, 0, 33_083, 0, 0);
    feed.report(600_000, 0, 0, &unit(10_000));
    feed.taken(1_000_000, 0, 33_083, 1, 0);
    feed.taken(1_400_000, 0, 33_083, 0, 0);
    feed.report(1_450_000, 0, 1, &unit(20_000));
    feed.taken(2_600_000, 0, 33_083, 0, 0);
    let window = |feed: &mut Feed, us| spans(feed, us, UnitRule::Window);
    assert_eq!(window(&mut feed, 1_300_000), [0.01]);
    assert_eq!(window(&mut feed, 1_900_000), [0.02, 0.01]);
    assert_eq!(window(&mut feed, 2_300_000), [0.01]);
    // The push of 2.6 s has no report yet.
    assert_eq!(window(&mut feed, 2_700_000), [0.0; 0]);
    feed.report(2_800_000, 0, 0, &unit(30_000));
    assert_eq!(window(&mut feed, 2_900_000), [0.03]);
}

#[test]
fn a_silent_neighbours_claim_drops_out_a_second_after_the_take() {
    // Three links of which the last stops reporting at 4 s, pushed to on.
    let steady = Steady::new(&PUSHES);
    let ctx = held(1, 600_000.0, true);
    let mut claims = |link: usize, k: i64| {
        let silent = link == 2 && k * BURST >= 4_000_000;
        let span = if link == 2 { 100_000 } else { 69_000 };
        let units = [claim(UNIT, span); 2];
        if silent { Vec::new() } else { units.to_vec() }
    };
    let (traces, _) = steady.read(7, &ctx, &mut claims);
    let level = |ms: usize| traces[(ms - 2_000) / 200].level.unwrap();
    // Its slower units read the level while they count: a third of the bytes,
    // three RAMP·YIELD over its `hi`, so U two over it ...
    let took = PUSHES[0] as f64;
    let share = (1.0 + took) / (1.0 + 3.0 * took);
    let slow = bounds(&[claim(UNIT, 100_000)], share).1 + 0.02;
    let fast = bounds(&[claim(UNIT, 69_000)], share).1;
    for ms in [2_400, 4_000, 4_600] {
        assert!((level(ms) - slow).abs() < 1e-6, "{ms}: {}", level(ms));
    }
    // ... and not once its last unit, taken at 3.755 s, is a second old.
    for ms in [4_800, 5_000, 6_800] {
        assert!((level(ms) - fast).abs() < 1e-6, "{ms}: {}", level(ms));
    }
}

#[test]
fn an_old_unit_stands_for_no_burst_of_another_share() {
    // Three links push until 4 s and then the first alone, which no longer
    // reports: its units read a third of the uplink, and it took all the
    // pushed bytes since.
    let mut feed = Feed::new(3);
    for k in 0..28 {
        let us = k * BURST + PUSH;
        for link in 0..3 {
            if link == 0 || us < 4_000_000 {
                feed.burst(us, link, u64::from(2 * UNIT), k, 2);
            }
            if us < 4_000_000 {
                feed.report(k * BURST + REPORT, link, k, &[claim(UNIT, 69_000); 2]);
            }
        }
    }
    let ctx = held(3, 1_250_000.0, true);
    let full = feed.read(4_000_000, &ctx);
    let uplink = full.level.unwrap();
    for us in [5_000_000, 6_000_000] {
        let t = feed.read(us, &ctx);
        // Nothing read says anything of the uplink now, and the reading is
        // the hold.
        assert_eq!((t.level, t.reading), (None, t.hold));
        let two = feed.by(us, &ctx, UnitRule::Latest);
        assert!((two.level.unwrap() - (uplink - lg2(3.0))).abs() < 0.01);
    }
}

#[test]
fn reports_out_of_order_read_as_in_order() {
    // The same units, in order and by reports swapped in pairs, so that an
    // older one's comes after a later one's.
    let read = |swap: bool| {
        let mut feed = Feed::new(2);
        for k in 0..16 {
            for link in 0..2 {
                feed.burst(k * BURST + PUSH, link, u64::from(2 * UNIT), k, 2);
                let of = if swap { k ^ 1 } else { k };
                let units = [claim(UNIT, 40_000 + 1_000 * of); 2];
                // The earlier of a pair waits for the later one's report.
                let us = (k | i64::from(swap)) * BURST + REPORT + (k & 1);
                feed.report(us, link, of, &units);
            }
        }
        feed.inputs(4_000_000, &ctx(), UnitRule::Window)
    };
    let (order, out_of_order) = (read(false), read(true));
    assert_eq!(taken(&order).len(), 8);
    assert_eq!(order, out_of_order);
}

#[test]
fn a_unit_of_more_bytes_than_were_sent_is_read_as_given_to_its_bounds() {
    let level = |bytes: u32, span: i64| {
        let steady = Steady::new(&PUSHES[..1]);
        let (traces, _) = steady.read(4, &held(1, 300_000.0, true), &mut |_, _| {
            vec![claim(bytes, span)]
        });
        traces.last().unwrap().level
    };
    // Past 64 KiB a unit's bytes count as that many: 1 MB in 0.2 s is.
    let most = 65_536 + FIRST as u32;
    assert_eq!(level(1_000_000, 200_000), level(most, 200_000));
    // And one of 2^32 - 1 in any span is released, or wasn't timed.
    for span in [0, 200_000, 4_000_000, i64::MAX, i64::MIN] {
        assert_eq!(level(u32::MAX, span), None, "{span}");
    }
}

/// A lone link that is pushed and reports `n` units a burst (of 100 bytes as
/// taken, so that the node delivers little), of one rate but for the first
/// `first`, which are twice as fast.
fn busy(n: usize, first: usize) -> Feed {
    let mut feed = Feed::new(1);
    for k in 0..16 {
        feed.burst(k * BURST + PUSH, 0, 100 * n as u64, k, n as u64);
        let units: Vec<Claim> = (0..n)
            .map(|i| claim(UNIT, if i < first { 5_000 } else { 10_000 }))
            .collect();
        feed.report(k * BURST + REPORT, 0, k, &units);
    }
    feed
}

#[test]
fn a_links_units_are_bounded() {
    let of = |n, first| {
        let ctx = held(1, 5_000_000.0, true);
        let mut feed = busy(n, first);
        let units = taken(&feed.inputs(4_000_000, &ctx, UnitRule::Window));
        let fast = units.iter().filter(|u| u.read_span < 0.008).count();
        let t = feed.by(4_000_000, &ctx, UnitRule::Window);
        (units.len(), fast, t.level.unwrap())
    };
    // Twelve units a second are all taken ...
    let (n, fast, twelve) = of(3, 1);
    assert_eq!((n, fast), (12, 4));
    // ... and of 40, 160 and 4000 the latest 32, in which the fast ones that
    // a burst of 10, of 40 or of 1000 begins with are or aren't.
    let e = |n: usize, fast: usize| {
        let span = fast as f64 * 0.005 + (n - fast) as f64 * 0.01;
        lg2(28_771.0 * n as f64 / span)
    };
    for (n, first, fast) in [(10, 2, 6), (40, 2, 0), (1_000, 968, 0), (1_000, 969, 1)] {
        let got = of(n, first);
        assert_eq!((got.0, got.1), (UNITS, fast));
        // A lone link reads the rate over all that is taken, the fast ones in
        // it or not, as none is of its two newest.
        let want = e(UNITS, fast);
        assert!((got.2 - want).abs() < 1e-6, "{n} {first}: {got:?}");
    }
    assert!((twelve - e(12, 4)).abs() < 1e-6);
}

#[test]
fn a_record_holds_the_units_pushed_last() {
    // 200 units taken at once, of which the first 140 are reported, each alone
    // and the first ones last: a reading takes the latest 32 of them.
    let mut feed = Feed::new(1);
    feed.burst(1_000_000, 0, 200 * u64::from(UNIT), 0, 200);
    for i in (0..140).rev() {
        let unit = Claim {
            unit: i,
            ..claim(UNIT, 10_000 + i)
        };
        feed.report(1_200_000 + 1_000 * (140 - i), 0, 0, &[unit]);
    }
    let got = spans(&mut feed, 1_500_000, UnitRule::Window);
    let want: Vec<f64> = (108..140)
        .rev()
        .map(|i| (10_000 + i) as f64 / 1e6)
        .collect();
    assert_eq!(got, want);
    // A report of the oldest that the record still has counts; one of the next
    // older is of none.
    for (first, counts) in [(72, true), (71, false)] {
        let mut feed = Feed::new(1);
        feed.burst(1_000_000, 0, 200 * u64::from(UNIT), 0, 200);
        let unit = Claim {
            unit: first,
            ..claim(UNIT, 10_000)
        };
        feed.report(1_200_000, 0, 0, &[unit]);
        let got = spans(&mut feed, 1_500_000, UnitRule::Window);
        assert_eq!(!got.is_empty(), counts);
    }
    // And of a report the last 32 units are read.
    for (more, counts) in [(31, true), (32, false)] {
        let mut feed = Feed::new(1);
        feed.taken(1_000_000, 0, u64::from(UNIT), 0, 0);
        let none = Claim {
            unit: 500,
            ..claim(UNIT, 10_000)
        };
        let units = [&[claim(UNIT, 10_000)][..], &vec![none; more]].concat();
        feed.report(1_200_000, 0, 0, &units);
        let got = spans(&mut feed, 1_500_000, UnitRule::Window);
        assert_eq!(!got.is_empty(), counts);
    }
}

// ---- Links that come and go ----

/// A stream of one neighbour's on link `link` from `us` on, for 2 s.
fn neighbour(feed: &mut Feed, link: usize, us: i64) {
    for k in 0..8 {
        let at = us + k * BURST;
        feed.probe(at + 1_000, link, 25_000);
        feed.burst(at + PUSH, link, 50_000, 100 + k, 2);
        feed.report(at + REPORT, link, 100 + k, &[claim(UNIT, 60_000); 2]);
    }
    feed.unsent(us + 2_000, link, 0);
}

#[test]
fn a_rejoin_inherits_nothing() {
    // Link 1's first neighbour: slow units, a round trip of 200 ms, unsent
    // bytes, 4 MB taken just before it leaves. The second joins at 3 s.
    let mut feed = Feed::new(2);
    let mut fresh = Feed::new(2);
    fresh.windows = Windows::new();
    fresh.windows.add(0, true);
    for f in [&mut feed, &mut fresh] {
        for k in 0..24 {
            f.burst(k * BURST + PUSH, 0, 60_000, k, 2);
            f.report(k * BURST + REPORT, 0, k, &[claim(UNIT, 70_000); 2]);
        }
    }
    for k in 0..12 {
        let us = k * BURST;
        feed.probe(us, 1, 200_000);
        feed.burst(us + PUSH, 1, 400_000, k, 2);
        feed.report(us + REPORT, 1, k, &[claim(UNIT, 900_000); 2]);
        feed.unsent(us, 1, 300_000);
    }
    // A report of its last units comes after the second joined.
    feed.report(3_100_000, 1, 11, &[claim(UNIT, 800_000); 2]);
    feed.present(2_990_000, 1, false);
    let before = feed.inputs(2_980_000, &ctx(), UnitRule::Window);
    assert!((before.links[0].base - 0.2).abs() < 1e-9);
    assert_eq!(before.unsent_newest, 300_000.0);
    assert!(taken(&before)[0].read_span > 0.8);
    // Its bytes stay the node's, and nothing else of it is left.
    let gone = feed.inputs(3_000_000, &ctx(), UnitRule::Window);
    assert_eq!(gone.links.len(), 1);
    assert_eq!((gone.present, gone.unsent_newest), (1.0, 0.0));
    assert!(gone.taken_2s > 3_000_000.0);

    feed.present(3_000_000, 1, true);
    fresh.run(3_000_000);
    fresh.windows.add(1, true);
    for f in [&mut feed, &mut fresh] {
        neighbour(f, 1, 3_000_000);
    }
    for us in (3_010_000..5_000_000).step_by(30_000) {
        let a = feed.inputs(us, &ctx(), UnitRule::Window);
        let b = fresh.inputs(us, &ctx(), UnitRule::Window);
        let links = |i: &Inputs| -> Vec<Link> {
            let mut l = i.links.clone();
            l.sort_by(|a, b| a.push_1s.total_cmp(&b.push_1s));
            l
        };
        assert_eq!(links(&a), links(&b), "{us}");
        assert_eq!(a.present, b.present);
    }
    // As a link removed and added again is.
    let mut again = Feed::new(2);
    for k in 0..12 {
        again.burst(k * BURST + PUSH, 1, 400_000, k, 2);
        again.report(k * BURST + REPORT, 1, k, &[claim(UNIT, 900_000); 2]);
    }
    again.unsent(0, 1, 9_000);
    again.run(3_000_000);
    again.windows.remove(at(3_000_000), 1);
    let out = again.inputs(3_010_000, &ctx(), UnitRule::Window);
    assert_eq!((out.links.len(), out.unsent_newest), (1, 0.0));
    // What comes of it late is of no link.
    again.unsent(3_020_000, 1, 77_000);
    again.taken(3_030_000, 1, 1_000_000, 99, 0);
    assert_eq!(
        again
            .inputs(3_050_000, &ctx(), UnitRule::Window)
            .unsent_newest,
        0.0
    );
    assert!(again.windows.add(1, true));
    let back = again.inputs(3_060_000, &ctx(), UnitRule::Window);
    assert_eq!(back.links.len(), 2);
    assert_eq!(back.links[1], Link::default());
}

#[test]
fn links_come_and_go_by_any_id() {
    let mut w = Windows::new();
    let ids = [usize::MAX, 0, 1 << 40, 17];
    let mut inputs = Inputs::default();
    let mut counts = Vec::new();
    for (i, &id) in ids.iter().enumerate() {
        assert!(w.add(id, true));
        // A link there stays as it is, present.
        assert!(!w.add(id, false));
        let link = id;
        let (bytes, class, unit) = (1_000 * (i as u64 + 1), Class::Push, None);
        let us = 100_000 * i as i64;
        w.observe(
            at(us),
            &Obs::Taken {
                link,
                bytes,
                class,
                unit,
            },
        );
        w.inputs(at(us + 50_000), &ctx(), UnitRule::Window, &mut inputs);
        counts.push(inputs.links.len());
    }
    assert_eq!(counts, [1, 2, 3, 4]);
    let pushes = |i: &Inputs| -> Vec<f64> { i.links.iter().map(|l| l.push_1s).collect() };
    assert_eq!(pushes(&inputs), [4_000.0, 3_000.0, 2_000.0, 1_000.0]);
    w.remove(at(410_000), 1 << 40);
    w.remove(at(410_000), 5);
    w.inputs(at(420_000), &ctx(), UnitRule::Window, &mut inputs);
    assert_eq!(pushes(&inputs), [4_000.0, 2_000.0, 1_000.0]);
    // Its bytes are the node's still.
    assert_eq!(inputs.push_1s, 10_000.0);
    // More links than a reading carries: the busiest of those there.
    for id in 100..140 {
        w.add(id, true);
        let (bytes, class, unit) = (id as u64, Class::Control, None);
        let o = Obs::Taken {
            link: id,
            bytes,
            class,
            unit,
        };
        w.observe(at(430_000), &o);
    }
    w.inputs(at(450_000), &ctx(), UnitRule::Window, &mut inputs);
    assert_eq!((inputs.links.len(), inputs.present), (LINKS, 43.0));
    assert_eq!(pushes(&inputs)[..3], [4_000.0, 2_000.0, 1_000.0]);
}

#[test]
fn a_meters_links_come_and_go() {
    let mut m = UplinkMeter::new(&[true, false]);
    let mut k = 0;
    // Whether what a link is pushed and reports counts, two seconds after what
    // the last was.
    let mut counts = |m: &mut UplinkMeter, link| {
        k += 1;
        let us = k * 2_000_000;
        for i in 0..2 {
            let taken = Obs::Taken {
                link,
                bytes: u64::from(UNIT),
                class: Class::Push,
                unit: Some((k * IDS + i) as u32),
            };
            m.observe(at(us), &taken);
        }
        let report = &report(us + 200_000, 0, k, &[claim(UNIT, 20_000); 2]);
        m.observe(at(us + 200_000), &Obs::Report { link, report });
        m.reading(at(us + 400_000), &ctx());
        m.trace().unwrap().level.is_some()
    };
    let joins = |m: &mut UplinkMeter, us, link| {
        let present = true;
        m.observe(at(us), &Obs::Present { link, present });
    };
    let mut of = |m: &mut UplinkMeter| [0, 1, 7, 8].map(|link| counts(m, link));
    assert_eq!(of(&mut m), [true, false, false, false]);
    assert!(m.add(7, true) && m.add(8, false));
    assert!(!m.add(7, false) && !m.add(8, true) && !m.add(0, false));
    assert_eq!(of(&mut m), [true, false, true, false]);
    joins(&mut m, 17_000_000, 1);
    joins(&mut m, 17_000_000, 8);
    assert_eq!(of(&mut m), [true; 4]);
    m.remove(at(25_000_000), 0);
    m.remove(at(25_000_000), 8);
    assert_eq!(of(&mut m), [false, true, true, false]);
    // A link that isn't there can't join.
    joins(&mut m, 33_000_000, 8);
    assert_eq!(of(&mut m), [false, true, true, false]);
}

// ---- Arbitrary streams ----

/// A random observation of links 0 to `links - 1`, its numbers of any kind.
fn garbage(d: &mut Draw, links: u64, now: Time) -> Obs<'static> {
    let link = d.below(links) as usize;
    let bytes = match d.below(4) {
        0 => d.next(),
        1 => u64::MAX,
        _ => d.below(100_000),
    };
    let class = d.pick(&Class::ALL);
    let nonce = d.below(6) as u32;
    match d.below(9) {
        0 | 1 => Obs::Taken {
            link,
            bytes,
            class,
            unit: Some(nonce),
        },
        2 => Obs::Unsent { link, bytes },
        3 => Obs::Probe { link, nonce },
        4 => Obs::Echo { link, nonce },
        5 if d.chance(0.2) => Obs::Present {
            link,
            present: d.chance(0.7),
        },
        6 => Obs::Queued {
            link,
            bytes,
            class,
            unit: None,
        },
        7 => Obs::Dropped { link, bytes },
        _ => Obs::Wrote {
            link,
            bytes,
            began: now,
        },
    }
}

/// The readings of a garbage stream's meter, as bits.
fn garbage_readings(seed: u64) -> Vec<Option<u64>> {
    let mut d = Draw(seed);
    let links = 1 + d.below(30);
    let mut m = UplinkMeter::new(&vec![true; links as usize]);
    let mut now = at(0);
    let mut out = Vec::new();
    for _ in 0..120 {
        now += match d.below(30) {
            0 => Duration::from_secs(d.below(20) as i64),
            1 => -Duration::from_millis(d.below(400) as i64),
            2 => Duration::from_nanos(d.next() as i64 / 4),
            _ => Duration::from_micros(d.below(60_000) as i64),
        };
        match d.below(12) {
            0..=4 => {
                let link = d.below(links) as usize;
                let report = random_report(&mut d, 0);
                m.observe(
                    now,
                    &Obs::Report {
                        link,
                        report: &report,
                    },
                );
            }
            5 if d.chance(0.2) => m.remove(now, d.below(links) as usize),
            6 if d.chance(0.2) => {
                m.add(d.below(links) as usize, d.chance(0.8));
            }
            _ => m.observe(now, &garbage(&mut d, links, now)),
        }
        if d.chance(0.15) {
            let ctx = Ctx {
                role: Role::Seed,
                cut: d.chance(0.5),
                copies: d.pick(&[0, 1, 7, 64, usize::MAX]),
                copy_rate: d.pick(&[0.0, 1.0, 327_680.0, 1e12]),
                alloc: ALLOC_UTILIZATION,
                elapsed: Duration::SECOND,
            };
            let got = m.reading(now, &ctx);
            let t = m.trace().unwrap();
            for v in [Some(t.reading), Some(t.estimate), t.level] {
                assert!(v.is_none_or(f64::is_finite), "{seed}: {t:?}");
            }
            assert!(
                got.is_some_and(|c| c.is_finite() && c >= 1_024.0),
                "{seed}: {t:?}"
            );
            out.push(got.map(f64::to_bits));
        }
    }
    out
}

#[test]
fn a_reading_of_any_stream_is_a_number() {
    let mut readings = 0;
    for seed in 0..2_000 {
        readings += garbage_readings(seed).len();
    }
    assert!(readings > 20_000, "{readings}");
}

#[test]
fn the_same_stream_reads_the_same_bits() {
    let mut distinct = std::collections::BTreeSet::new();
    for seed in 0..200 {
        let first = garbage_readings(seed);
        assert_eq!(first, garbage_readings(seed));
        distinct.extend(first);
    }
    assert!(distinct.len() > 100, "{}", distinct.len());
}

#[test]
fn a_reports_garbage_is_held_to_the_second_and_the_bounds_of_a_unit() {
    // Two honest links, and a third whose reports are garbage, to 2 s: the
    // bounds of each unit it reports are numbers, and none of its units
    // outlives its take by over a second, whatever was said of it.
    for seed in 0..300 {
        let mut d = Draw(seed);
        let mut feed = Feed::new(3);
        for k in 0..12 {
            for link in 0..3 {
                feed.burst(k * BURST + PUSH, link, u64::from(2 * UNIT), k, 2);
                if link < 2 {
                    feed.report(k * BURST + REPORT, link, k, &[claim(UNIT, 69_000); 2]);
                } else if k < 8 {
                    let r = random_report(&mut d, (k * IDS) as u32);
                    feed.push(k * BURST + REPORT, Event::Report(2, r));
                }
            }
        }
        let t = feed.read(2_000_000, &ctx());
        assert!(t.level.unwrap().is_finite(), "{seed}: {t:?}");
        let late = feed.inputs(3_000_000, &ctx(), UnitRule::Window);
        let left: Vec<usize> = late
            .links
            .iter()
            .map(|l| l.units.iter().filter(|u| u.bytes > 0.0).count())
            .collect();
        assert_eq!(left.iter().filter(|&&n| n == 0).count(), 1, "{left:?}");
    }
}
