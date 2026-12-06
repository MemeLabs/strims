// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The meter's state: a node's observations ([`Obs`]) in, a reading's
//! [`Inputs`] out ([`Windows::inputs`]).
//!
//! # Links
//!
//! A link is an id its owner gives it ([`Obs`]'s `link`), there from
//! [`Windows::add`] to [`Windows::remove`]; ids come and go at any time, in
//! any order, and an id's owner removes it before it adds it again. An
//! observation of an id that isn't there is ignored. A neighbour that leaves
//! ([`Obs::Present`]) leaves nothing on its id: its units, its path measure,
//! its windows and its unsent level are cleared, so one that joins on the id
//! again is a new link, with what was observed on the id since the departure
//! (a link's first probe may come before its `Present`) and nothing of before
//! it. Its bytes stay in the node's sums, which are of what the node's links
//! took. A join clears the units and the unsent level again. The node's unsent
//! bytes drop by a level cleared, which `dl` reads as bytes delivered.
//!
//! # Windows
//!
//! Every window is summed from steps of [`STEP`], and a reading's windows end
//! at the grid point g at or before it: they count every observation before g
//! and none at or after it. A link's unsent level holds from its sample to the
//! next or to a change of its presence; that, a link's path reading and what
//! its neighbour reported of its units are as of the latest observation.
//! Observations come in time order; one earlier than an
//! observation before it counts at the later one's step. Over the same
//! observations of links that don't rejoin, the inputs are the raw fields of
//! the [`Tokenizer`]'s tokens ([`Inputs::set`]) but for the units, and with
//! [`UnitRule::Latest`]'s those too.
//!
//! # Paths
//!
//! A link's path reading gives a reading three values: the latest round trip
//! ([`PathReading::rtt`]), the least of the base window ([`PathReading::base`],
//! 0 without one) and the latest echo's age at the reading
//! ([`PathReading::age`]), all 0 before the first echo. It is that of the
//! link's own [`PathMeter`] over its [`Obs::Taken`], [`Obs::Probe`] and
//! [`Obs::Echo`], read at the reading, until the owner, one that measures its
//! links' paths itself, gives one ([`Windows::path`]): from there on it is the
//! one given last, and the link keeps no measure of its own. A path measure of
//! the same bytes, probes and echoes gives the same values, whichever it is:
//! the base window moves with the clock alone, so an owner gives a reading's
//! path as its measure reads it then.
//!
//! # Units
//!
//! A link's record holds the units the node pushed on it, each by the step its
//! last bytes were taken in ([`Obs::Taken`] of [`Class::Push`]) and by what the
//! neighbour reported of it. [`UnitRule::Window`] takes the units of the
//! second to g that are reported: those whose last take is in the steps the
//! link's share of the pushed bytes is summed over, so that a unit's rate and
//! the share it is divided by are of the same takes, also while a queue the
//! units waited in drains.
//!
//! - **The neighbour dates nothing.** A unit is of the second the node took it
//!   in, whenever and however often it is reported, and by a clock or none (a
//!   PUSH_READ has a span alone). A report of a unit that isn't in the record
//!   is ignored; of one that is, the last report stands.
//! - **A unit goes a second after its last take.** `E` is a rate of the link's
//!   over its share of the pushes; a unit that stayed for longer would stand
//!   for a burst of another share, as links start and stop being pushed to,
//!   and a neighbour that fell silent would go on bounding the uplink by its
//!   last claim.
//! - **A link counts as long as its units are reported in time.** One that
//!   takes a unit every p seconds, reported d after it was taken (its wait at
//!   the transports and in the uplink's queue, the way and back, and up to a
//!   report's cadence), has a unit at every reading where p + d is under a
//!   second, at some where d is, and else at none. p is under a second from a
//!   262 kbit/s copy on; past a 33.5 Mbit/s one d has to be under the time of
//!   `PUSHED` units too.
//! - **A unit's id is the caller's**, one of its own on the link for as long as
//!   it may be in the record: a `u32` names no swarm, so a caller whose link
//!   carries pushes of several swarms gives each (swarm, unit) an id there.
//!   A unit pushed on the link again within the second is the same unit, taken
//!   then; after it, another.
//!
//! [`UnitRule::Latest`] takes the two units reported last, whichever they are.
//!
//! # Bounds
//!
//! A link holds 201 rows of two counters (the 2 s it is ranked over and the
//! step being filled), a [`PathMeter`] or the path reading given it, and the
//! record of the last `PUSHED` units it was pushed in the last second, about
//! 10 KB; the node 1001 rows of four, 32 KB. A reading's [`Inputs`] are 13 KB.
//! The links are those the owner added and hasn't removed, as many as its
//! connections: no observation adds one, no report adds a unit, and no push
//! grows a record. An observation costs a constant (a push a pass over the
//! record, a report one for each of its last [`UNITS`] units, an unsent level
//! or a change of presence a pass over the links), a reading a pass over the
//! windows' steps. Neither allocates; [`Windows::add`] does.
//!
//! [`Tokenizer`]: crate::looped_meter::Tokenizer

use std::collections::VecDeque;

use strims_base::path::{PathMeter, PathReading};
use strims_base::time::{Duration, Time};

use super::program::{Inputs, LINKS, Link, QUEUE_BINS, UNITS, Unit, UnitRule};
use crate::looped_meter::{BIN, BINS};
use crate::meter_obs::{Class, Ctx, Obs, Report};
use crate::step_ring::{Ring, STEP, step_of};

/// A duration in steps.
const fn steps(d: Duration) -> i64 {
    d.as_nanos() / STEP.as_nanos()
}

/// The second the shares of the pushed bytes are of, and the units pushed in
/// it.
pub(super) const SHARE: i64 = steps(Duration::SECOND);
/// The spans of the node's bytes taken. Links are ranked by theirs over the
/// first.
const TAKEN_2S: i64 = steps(Duration::from_secs(2));
const TAKEN_10S: i64 = steps(Duration::from_secs(10));
const BIN_STEPS: i64 = steps(BIN);
/// The steps from the last of bin 19 to the last of bin 0.
const OLDEST: i64 = (BINS as i64 - 1) * BIN_STEPS;

// The node's row: the bytes its links took, pushed and of every class the
// protocol's runner writes, then the unsent levels at the step's end.
const N_PUSH: usize = 0;
const N_TAKEN: usize = 1;
const N_UNSENT_SUM: usize = 2;
const N_UNSENT_LINKS: usize = 3;
const N_COLS: usize = 4;

// A link's row: the bytes it took, pushed and all told (its probes' too).
const L_PUSH: usize = 0;
const L_ALL: usize = 1;
const L_COLS: usize = 2;

/// Adds `v` to column `col` of the newest row.
fn add<const K: usize>(rows: &mut Ring<K>, col: usize, v: u64) {
    if let Some(c) = rows.head_mut().and_then(|r| r.get_mut(col)) {
        *c = c.saturating_add(v);
    }
}

/// The most pushed units a link's record holds: as many as a 33.5 Mbit/s copy
/// pushes in the second it is kept for (a unit is 8 chunks of 4 KiB). Of a
/// faster copy's the oldest go first.
pub(super) const PUSHED: usize = 128;

/// A unit the node pushed on a link: the step its last bytes were taken in,
/// and what the neighbour reported of it last, if it has.
#[derive(Clone, Copy, Debug)]
struct Pushed {
    id: u32,
    taken: i64,
    read: Option<Unit>,
}

#[derive(Clone, Debug)]
struct LinkState {
    id: usize,
    present: bool,
    /// The link's own measure of its path, until the owner gives a reading.
    path: Option<PathMeter>,
    /// The path reading the owner gave last, from then on.
    given: Option<PathReading>,
    unsent: u64,
    rows: Ring<L_COLS>,
    /// The units pushed in the last second, in the order of their first
    /// takes. Bound: [`PUSHED`].
    pushed: VecDeque<Pushed>,
    /// The two units reported last, the latest first.
    latest: [Unit; 2],
}

impl LinkState {
    fn new(id: usize, present: bool) -> Self {
        LinkState {
            id,
            present,
            path: Some(PathMeter::new()),
            given: None,
            unsent: 0,
            rows: Ring::new(TAKEN_2S + 1),
            pushed: VecDeque::with_capacity(PUSHED),
            latest: [Unit::default(); 2],
        }
    }

    /// Takes the link's presence. Returns whether its unsent level changed.
    fn set_present(&mut self, present: bool) -> bool {
        if present == self.present {
            return false;
        }
        self.present = present;
        self.pushed.clear();
        self.latest = [Unit::default(); 2];
        if !present {
            self.path = self.path.take().map(|_| PathMeter::new());
            self.given = None;
            self.rows.clear();
        }
        std::mem::take(&mut self.unsent) != 0
    }

    /// Takes bytes of pushed unit `id`, in step `step`.
    fn took(&mut self, id: u32, step: i64) {
        // No reading from here on takes a unit taken before.
        let first = step - SHARE;
        let mut pushed = self.pushed.iter_mut().rev();
        if let Some(p) = pushed.find(|p| p.id == id && p.taken >= first) {
            p.taken = step;
            return;
        }
        self.pushed.retain(|p| p.taken >= first);
        if self.pushed.len() >= PUSHED {
            self.pushed.pop_front();
        }
        self.pushed.push_back(Pushed {
            id,
            taken: step,
            read: None,
        });
    }

    fn report(&mut self, r: &Report) {
        // A longer report's last units are the ones a reading takes.
        let skip = r.units.len().saturating_sub(UNITS);
        for u in r.units.iter().skip(skip) {
            let unit = Unit {
                bytes: f64::from(u.bytes),
                read_span: u.last_us.saturating_sub(u.first_us) as f64 / 1e6,
            };
            let [latest, _] = self.latest;
            self.latest = [unit, latest];
            if let Some(p) = self.pushed.iter_mut().rev().find(|p| p.id == u.unit) {
                p.read = Some(unit);
            }
        }
    }

    /// The units `rule` takes of a reading whose windows' last step is `last`,
    /// the latest first.
    fn units(&self, rule: UnitRule, last: i64) -> [Unit; UNITS] {
        let mut out = [Unit::default(); UNITS];
        match rule {
            UnitRule::Window => {
                let second = last - SHARE + 1..=last;
                let read = self.pushed.iter().rev();
                let read = read.filter(|p| second.contains(&p.taken));
                for (slot, u) in out.iter_mut().zip(read.filter_map(|p| p.read)) {
                    *slot = u;
                }
            }
            UnitRule::Latest => {
                for (slot, u) in out.iter_mut().zip(self.latest) {
                    *slot = u;
                }
            }
        }
        out
    }
}

/// A node's links over time (see the [module docs](self)).
#[derive(Clone, Debug)]
pub struct Windows {
    /// By id, ascending. Bound: the links the owner added.
    links: Vec<LinkState>,
    rows: Ring<N_COLS>,
    /// The unsent bytes now over every link, and the links with any.
    unsent: [u64; 2],
    /// Present links by bytes taken over the last 2 s.
    order: Vec<(u64, usize)>,
}

impl Default for Windows {
    fn default() -> Self {
        Windows {
            links: Vec::new(),
            rows: Ring::new(TAKEN_10S + 1),
            unsent: [0; 2],
            order: Vec::new(),
        }
    }
}

impl Windows {
    /// The state of a node without links.
    pub fn new() -> Self {
        Windows::default()
    }

    fn find(&self, id: usize) -> Result<usize, usize> {
        self.links.binary_search_by_key(&id, |l| l.id)
    }

    /// Adds link `id`, its neighbour there or not, with nothing observed of
    /// it, and returns true. Where an id is there already it does nothing and
    /// returns false: the link keeps its state and its presence, and the owner
    /// [removes](Self::remove) it first to have a new one.
    pub fn add(&mut self, id: usize, present: bool) -> bool {
        let Err(i) = self.find(id) else {
            return false;
        };
        self.links.insert(i, LinkState::new(id, present));
        self.order.reserve(self.links.len());
        true
    }

    /// Forgets link `id` at `now`. Its bytes stay in the node's sums.
    pub fn remove(&mut self, now: Time, id: usize) {
        self.advance(now);
        if let Ok(i) = self.find(id) {
            self.links.remove(i);
            self.recompute_unsent();
        }
    }

    /// Link `id`'s path as its owner measures it, as of now; `None` before
    /// its first echo. Of an id that isn't there it is ignored.
    pub fn path(&mut self, id: usize, reading: Option<PathReading>) {
        if let Some(l) = self.find(id).ok().and_then(|i| self.links.get_mut(i)) {
            (l.path, l.given) = (None, reading);
        }
    }

    /// Opens the node's rows up to `now`'s step, and returns the newest's.
    fn advance(&mut self, now: Time) -> i64 {
        let [sum, links] = self.unsent;
        self.rows.advance(step_of(now), [0, 0, sum, links])
    }

    /// Recomputes the node's current unsent levels over every link and writes
    /// them into the newest step's row.
    fn recompute_unsent(&mut self) {
        let (mut sum, mut with) = (0u64, 0u64);
        for l in &self.links {
            sum = sum.saturating_add(l.unsent);
            with += u64::from(l.unsent > 0);
        }
        self.unsent = [sum, with];
        if let Some([_, _, s, w]) = self.rows.head_mut() {
            (*s, *w) = (sum, with);
        }
    }

    /// Takes one observation at `now`. An observation of a link that isn't
    /// there is ignored.
    pub fn observe(&mut self, now: Time, obs: &Obs<'_>) {
        let step = self.advance(now);
        let link = match *obs {
            Obs::Queued { link, .. }
            | Obs::Taken { link, .. }
            | Obs::Dropped { link, .. }
            | Obs::Wrote { link, .. }
            | Obs::Probe { link, .. }
            | Obs::Echo { link, .. }
            | Obs::Report { link, .. }
            | Obs::Unsent { link, .. }
            | Obs::Present { link, .. } => link,
        };
        let Some(l) = self.find(link).ok().and_then(|i| self.links.get_mut(i)) else {
            return;
        };
        l.rows.advance(step, [0; L_COLS]);
        match *obs {
            Obs::Taken {
                bytes, class, unit, ..
            } => {
                if let Some(p) = &mut l.path {
                    p.wrote(bytes, class != Class::Probe);
                }
                add(&mut l.rows, L_ALL, bytes);
                if class == Class::Push {
                    add(&mut l.rows, L_PUSH, bytes);
                    add(&mut self.rows, N_PUSH, bytes);
                    if let Some(id) = unit {
                        l.took(id, step);
                    }
                }
                if class.runner() {
                    add(&mut self.rows, N_TAKEN, bytes);
                }
            }
            Obs::Probe { nonce, .. } => {
                if let Some(p) = &mut l.path {
                    p.probe(nonce, now);
                }
            }
            Obs::Echo { nonce, .. } => {
                let _ = l.path.as_mut().map(|p| p.echo(nonce, now));
            }
            Obs::Report { report, .. } => l.report(report),
            Obs::Unsent { bytes, .. } => {
                l.unsent = bytes;
                self.recompute_unsent();
            }
            Obs::Present { present, .. } => {
                if l.set_present(present) {
                    self.recompute_unsent();
                }
            }
            Obs::Queued { .. } | Obs::Dropped { .. } | Obs::Wrote { .. } => {}
        }
    }

    /// Sets `out` to the inputs of a reading at `now` under `ctx`, in the
    /// buffer it has: of the present links the [`LINKS`] that took the most
    /// bytes over the last 2 s, the most first, ties by id, and of each the
    /// units `rule` takes.
    pub fn inputs(&mut self, now: Time, ctx: &Ctx, rule: UnitRule, out: &mut Inputs) {
        // Every window ends with the step before the one that holds now.
        let last = self.advance(now) - 1;
        let mut links = std::mem::take(&mut out.links);
        links.clear();
        self.order.clear();
        for (i, l) in self.links.iter().enumerate() {
            if l.present {
                self.order
                    .push((l.rows.sum(L_ALL, last - TAKEN_2S + 1, last), i));
            }
        }
        let present = self.order.len() as f64;
        self.order
            .sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for l in self
            .order
            .iter()
            .take(LINKS)
            .filter_map(|&(_, i)| self.links.get(i))
        {
            let secs = |d: Option<Duration>| d.map_or(0.0, Duration::as_secs_f64);
            let path = l.path.as_ref().map_or(l.given, |p| p.reading(now));
            links.push(Link {
                push_1s: l.rows.sum(L_PUSH, last - SHARE + 1, last) as f64,
                rtt: secs(path.map(|p| p.rtt)),
                base: secs(path.and_then(|p| p.base)),
                echo_age: secs(path.map(|p| p.age(now))),
                units: l.units(rule, last),
            });
        }

        let sum = |col, span| self.rows.sum(col, last - span + 1, last) as f64;
        let level = |col, step| {
            self.rows
                .get(step)
                .and_then(|r| r.get(col))
                .map_or(0.0, |&v| v as f64)
        };
        let mut unsent_links = [0.0; QUEUE_BINS];
        for (k, slot) in (0..).zip(&mut unsent_links) {
            *slot = level(N_UNSENT_LINKS, last - k * BIN_STEPS);
        }
        *out = Inputs {
            rule,
            copies: ctx.copies as f64,
            copy_rate: ctx.copy_rate,
            alloc: ctx.alloc,
            present,
            cut: ctx.cut,
            push_1s: sum(N_PUSH, SHARE),
            taken_2s: sum(N_TAKEN, TAKEN_2S),
            taken_10s: sum(N_TAKEN, TAKEN_10S),
            taken_oldest: self
                .rows
                .sum(N_TAKEN, last - OLDEST - BIN_STEPS + 1, last - OLDEST)
                as f64,
            unsent_newest: level(N_UNSENT_SUM, last),
            unsent_oldest: level(N_UNSENT_SUM, last - OLDEST),
            unsent_links,
            links,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meter_obs::UnitReport;

    #[test]
    fn a_links_state_and_the_nodes_are_as_small_as_the_docs_say() {
        let row = size_of::<u64>();
        let link = size_of::<LinkState>()
            + (TAKEN_2S as usize + 1) * L_COLS * row
            + PUSHED * size_of::<Pushed>();
        assert!((9_800..11_000).contains(&link), "{link}");
        let node = (TAKEN_10S as usize + 1) * N_COLS * row;
        assert!((31_000..33_000).contains(&node), "{node}");
        let inputs = size_of::<Inputs>() + LINKS * size_of::<Link>();
        assert!((12_500..13_800).contains(&inputs), "{inputs}");
        // The record is whole from the start and grows no further, by pushes
        // or by reports.
        let mut l = LinkState::new(0, true);
        let full = l.pushed.capacity();
        let units = (0..1_000).map(|unit| UnitReport {
            unit,
            ..UnitReport::default()
        });
        let report = Report {
            units: units.collect(),
            ..Report::default()
        };
        for id in 0..1_000 {
            l.took(id, 1);
            l.report(&report);
        }
        assert_eq!((l.pushed.len(), l.pushed.capacity()), (PUSHED, full));
        // And holds no unit of before the second.
        l.took(2_000, 1 + SHARE);
        assert_eq!(l.pushed.len(), PUSHED);
        l.took(2_001, 2 + SHARE);
        assert_eq!(l.pushed.len(), 2);
    }

    /// The path inputs of a link, for an hour of writes, probes and echoes,
    /// some lost, some forged, with silences in which a base goes: of its own
    /// measure, and of an owner's given at each reading.
    #[test]
    fn a_path_its_owner_gives_reads_as_the_links_own() {
        let ms = Duration::from_millis;
        let mut now = Time::from_unix_millis(1_700_000_000_000);
        let ctx = Ctx {
            role: crate::meter_obs::Role::Seed,
            cut: false,
            copies: 1,
            copy_rate: 250_000.0,
            alloc: crate::swarm_controller::legacy::scheduler_peer::push::seed::ALLOC_UTILIZATION,
            elapsed: Duration::ZERO,
        };
        let mut state = 7u64;
        let mut draw = |n: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) % n
        };
        let (mut own, mut given) = (Windows::new(), Windows::new());
        for w in [&mut own, &mut given] {
            assert!(w.add(3, true));
        }
        let mut path = PathMeter::new();
        // Echoes on their way, by when they come.
        let mut echoes: VecDeque<(Time, u32)> = VecDeque::new();
        let (mut a, mut b) = (Inputs::default(), Inputs::default());
        let (mut based, mut baseless) = (0, 0);
        for k in 0..40_000u32 {
            now += if draw(4_000) == 0 {
                Duration::from_secs(700)
            } else {
                ms(1 + draw(120) as i64)
            };
            while echoes.front().is_some_and(|e| e.0 <= now) {
                let Some((at, nonce)) = echoes.pop_front() else {
                    break;
                };
                let _ = path.echo(nonce, at);
                own.observe(at, &Obs::Echo { link: 3, nonce });
            }
            let taken = Obs::Taken {
                link: 3,
                bytes: 1 + draw(6_000),
                class: Class::Push,
                unit: Some(k / 8),
            };
            let Obs::Taken { bytes, .. } = taken else {
                return;
            };
            path.wrote(bytes, true);
            own.observe(now, &taken);
            given.observe(now, &taken);
            if path.probe_due(now, ms(200)) {
                let probe = Obs::Taken {
                    link: 3,
                    bytes: 9,
                    class: Class::Probe,
                    unit: None,
                };
                path.wrote(9, false);
                path.probe(k, now);
                own.observe(now, &probe);
                own.observe(now, &Obs::Probe { link: 3, nonce: k });
                given.observe(now, &probe);
                // One in ten is lost and one in forty answered by a nonce of
                // no probe.
                let nonce = if draw(40) == 0 { k + 1_000_000 } else { k };
                let due = now + ms(20 + draw(300) as i64);
                if draw(10) > 0 && echoes.back().is_none_or(|e| e.0 < due) {
                    echoes.push_back((due, nonce));
                }
            }
            given.path(3, path.reading(now));
            own.inputs(now, &ctx, UnitRule::Window, &mut a);
            given.inputs(now, &ctx, UnitRule::Window, &mut b);
            assert_eq!(a, b, "{k}");
            let l = a.links.first().copied().unwrap_or_default();
            based += u32::from(l.base > 0.0);
            baseless += u32::from(l.base == 0.0 && l.rtt > 0.0);
            assert!(l.base <= l.rtt || l.base == 0.0, "{l:?}");
        }
        assert!(based > 30_000 && baseless > 0, "{based} {baseless}");
        // A departure takes the path along.
        for w in [&mut own, &mut given] {
            let present = false;
            w.observe(now, &Obs::Present { link: 3, present });
            let present = true;
            w.observe(now, &Obs::Present { link: 3, present });
            w.inputs(now, &ctx, UnitRule::Window, &mut a);
            let l = a.links.first().copied().unwrap_or_default();
            assert_eq!((l.rtt, l.base, l.echo_age), (0.0, 0.0, 0.0));
        }
    }
}
