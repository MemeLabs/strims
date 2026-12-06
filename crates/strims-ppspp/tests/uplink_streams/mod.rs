// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Streams of observations for the uplink meter's tests.

#![allow(dead_code, unreachable_pub)]

use std::collections::BTreeMap;

use strims_base::time::{Duration, Time};
use strims_ppspp::meter_obs::{Class, Ctx, Obs, Report, Role, UnitReport};
use strims_ppspp::swarm_controller::legacy::scheduler_peer::push::seed::ALLOC_UTILIZATION;
use strims_ppspp::uplink_meter::UplinkMeter;
use strims_ppspp::uplink_meter::program::{Inputs, Trace, UnitRule, trace};
use strims_ppspp::uplink_meter::windows::Windows;

/// A unit's first frame, as the program takes it.
pub const FIRST: f64 = 4312.0;
/// A whole unit's bytes: eight frames, the first of which signs it.
pub const UNIT: u32 = 33_083;
/// How often a stream's links take a burst and their neighbours report, µs.
pub const BURST: i64 = 250_000;
/// When in it a neighbour's report comes.
pub const REPORT: i64 = 240_000;
/// When in it the burst is taken: past the grid's points.
pub const PUSH: i64 = 5_000;

/// splitmix64.
pub struct Draw(pub u64);

impl Draw {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// One of 0 to `n - 1`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// Whether something of chance `p` happens.
    pub fn chance(&mut self, p: f64) -> bool {
        self.range(0.0, 1.0) < p
    }

    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * ((self.next() >> 11) as f64 / (1u64 << 53) as f64)
    }

    pub fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len() as u64) as usize]
    }
}

/// `us` past an origin on the 10 ms grid.
pub fn at(us: i64) -> Time {
    Time::from_unix_millis(1_700_000_000_000) + Duration::from_micros(us)
}

/// The ids of a burst's units begin at its number times this.
pub const IDS: i64 = 1_000;

/// A unit a neighbour reports: which of the units its burst took, by its place
/// among them past `unit` (a place they don't have names one of another burst
/// or none), its bytes, its read span and its age at the report, µs.
#[derive(Clone, Copy, Debug)]
pub struct Claim {
    pub unit: i64,
    pub bytes: u32,
    pub span: i64,
    pub age: i64,
}

/// A unit read just before its report, the next of its burst's that it names.
pub fn claim(bytes: u32, span: i64) -> Claim {
    Claim {
        unit: 0,
        bytes,
        span,
        age: 0,
    }
}

/// A unit read at `rate` (B/s) past its first frame.
pub fn at_rate(rate: f64) -> Claim {
    let b = 16_384.0;
    claim((b + FIRST) as u32, (b / rate * 1e6).round() as i64)
}

/// A report that came at `us` with `claims` of the units of burst `k`, by the
/// clock of a neighbour `offset` µs ahead.
pub fn report(us: i64, offset: i64, k: i64, claims: &[Claim]) -> Report {
    let to_us = us.saturating_add(offset);
    Report {
        units: claims
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let last_us = to_us.saturating_sub(c.age);
                UnitReport {
                    unit: (k * IDS + i as i64 + c.unit) as u32,
                    first_us: last_us.saturating_sub(c.span),
                    last_us,
                    bytes: c.bytes,
                    frames: Vec::new(),
                }
            })
            .collect(),
        bytes: claims.iter().map(|c| u64::from(c.bytes)).sum(),
        from_us: to_us.saturating_sub(BURST),
        to_us,
    }
}

pub enum Event {
    Obs(Obs<'static>),
    Report(usize, Report),
}

/// A meter, and the state it keeps, fed a stream's events.
pub struct Feed {
    pub meter: UplinkMeter,
    pub windows: Windows,
    queue: BTreeMap<(i64, u64), Event>,
    seq: u64,
}

impl Feed {
    /// Of links 0 to `links - 1`, all present.
    pub fn new(links: usize) -> Self {
        let mut windows = Windows::new();
        for i in 0..links {
            windows.add(i, true);
        }
        Feed {
            meter: UplinkMeter::new(&vec![true; links]),
            windows,
            queue: BTreeMap::new(),
            seq: 0,
        }
    }

    /// Queues an event at `us`.
    pub fn push(&mut self, us: i64, e: Event) {
        self.seq += 1;
        self.queue.insert((us, self.seq), e);
    }

    /// Pushed bytes that a link takes, of unit `i` of burst `k`.
    pub fn taken(&mut self, us: i64, link: usize, bytes: u64, k: i64, i: i64) {
        let (class, unit) = (Class::Push, Some((k * IDS + i) as u32));
        self.push(
            us,
            Event::Obs(Obs::Taken {
                link,
                bytes,
                class,
                unit,
            }),
        );
    }

    /// Pushed bytes that a link takes, of `n` units of burst `k`.
    pub fn burst(&mut self, us: i64, link: usize, bytes: u64, k: i64, n: u64) {
        for i in 0..n {
            let bytes = bytes / n + if i == 0 { bytes % n } else { 0 };
            self.taken(us, link, bytes, k, i as i64);
        }
    }

    /// A report of units of burst `k`.
    pub fn report(&mut self, us: i64, link: usize, k: i64, claims: &[Claim]) {
        // A neighbour's clock is another than the node's.
        let offset = 7_000_000_000 * (link as i64 - 2);
        self.push(us, Event::Report(link, report(us, offset, k, claims)));
    }

    /// A probe at `us` whose echo comes `rtt` µs later.
    pub fn probe(&mut self, us: i64, link: usize, rtt: i64) {
        let nonce = (us / 1_000) as u32;
        self.push(us, Event::Obs(Obs::Probe { link, nonce }));
        self.push(us + rtt, Event::Obs(Obs::Echo { link, nonce }));
    }

    pub fn unsent(&mut self, us: i64, link: usize, bytes: u64) {
        self.push(us, Event::Obs(Obs::Unsent { link, bytes }));
    }

    pub fn present(&mut self, us: i64, link: usize, present: bool) {
        self.push(us, Event::Obs(Obs::Present { link, present }));
    }

    /// Feeds what is queued before `us`.
    pub fn run(&mut self, us: i64) {
        while let Some(e) = self.queue.first_entry() {
            if e.key().0 >= us {
                return;
            }
            let ((us, _), event) = e.remove_entry();
            let obs = match &event {
                Event::Obs(o) => *o,
                Event::Report(link, report) => Obs::Report {
                    link: *link,
                    report,
                },
            };
            self.meter.observe(at(us), &obs);
            self.windows.observe(at(us), &obs);
        }
    }

    /// The meter's reading at `us`, at least 200 ms after its last.
    pub fn read(&mut self, us: i64, ctx: &Ctx) -> Trace {
        self.run(us);
        let read = self.meter.reading(at(us), ctx);
        let t = *self.meter.trace().unwrap();
        assert!(read.unwrap().is_finite());
        assert_eq!(t, self.by(us, ctx, UnitRule::Window));
        t
    }

    /// What the state's reading at `us` by `rule` is.
    pub fn by(&mut self, us: i64, ctx: &Ctx, rule: UnitRule) -> Trace {
        trace(&self.inputs(us, ctx, rule))
    }

    /// The inputs of a reading at `us`.
    pub fn inputs(&mut self, us: i64, ctx: &Ctx, rule: UnitRule) -> Inputs {
        self.run(us);
        let mut inputs = Inputs::default();
        self.windows.inputs(at(us), ctx, rule, &mut inputs);
        inputs
    }
}

/// A seed's context with `copies` copies and the hold at `held` B/s.
pub fn held(copies: usize, held: f64, cut: bool) -> Ctx {
    Ctx {
        role: Role::Seed,
        cut,
        copies,
        // (copies + 1/2)·copy rate/alloc is the hold.
        copy_rate: held * ALLOC_UTILIZATION / (copies as f64 + 0.5) - 1.0,
        alloc: ALLOC_UTILIZATION,
        elapsed: Duration::from_secs(12),
    }
}

/// A node whose links each take `push` bytes a second, in a burst of `units`
/// units every [`BURST`], and report after each the units `claims` gives of a
/// link and a burst.
pub struct Steady<'a> {
    pub push: &'a [u64],
    /// The links present: those past the pushed ones are silent.
    pub present: usize,
    pub units: u64,
    /// The round trip past the base of the pushed links' probes, µs.
    pub excess: i64,
    /// The bytes the first link's transport holds unsent.
    pub unsent: u64,
}

impl<'a> Steady<'a> {
    /// Of two units a burst, and no queue.
    pub fn new(push: &'a [u64]) -> Self {
        Steady {
            push,
            present: push.len(),
            units: 2,
            excess: 0,
            unsent: 0,
        }
    }

    /// Its stream over `secs`, its readings under `ctx` from 2 s on every
    /// 200 ms, and the feed past it.
    pub fn read(
        &self,
        secs: i64,
        ctx: &Ctx,
        claims: &mut dyn FnMut(usize, i64) -> Vec<Claim>,
    ) -> (Vec<Trace>, Feed) {
        let mut feed = Feed::new(self.present);
        feed.unsent(0, 0, self.unsent);
        for k in 0..secs * 1_000_000 / BURST {
            for (link, &push) in self.push.iter().enumerate() {
                let us = k * BURST + PUSH;
                feed.burst(us, link, push / 4, k, self.units);
                let excess = if k == 0 { 0 } else { self.excess };
                feed.probe(us, link, 30_000 + excess);
                let units = claims(link, k);
                feed.report(k * BURST + REPORT, link, k, &units);
            }
        }
        let mut out = Vec::new();
        for us in (2_000_000..=secs * 1_000_000).step_by(200_000) {
            out.push(feed.read(us, ctx));
        }
        (out, feed)
    }
}

/// log₂.
pub fn lg2(x: f64) -> f64 {
    x.log2()
}
