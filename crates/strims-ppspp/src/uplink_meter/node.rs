// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The meter in a node ([`UploadMeterKind`]): what its
//! [`Runner`](crate::Runner) feeds it, and which of its readings decide
//! anything.
//!
//! # When it runs
//!
//! While the kind asks for it and the node seeds a swarm whose copies it
//! allocates itself (`PushMode::Hybrid`, not `SeedAllocation::Admission`): a
//! node that seeds none keeps no meter. Its links are the runner's peers, each
//! present from the moment it is added to the one it is removed, whatever it
//! says of itself; each takes an id of its own, which no other peer gets.
//!
//! # What it is fed
//!
//! - **Bytes taken** ([`Obs::Taken`]), as
//!   [`Runner::poll_transmit`](crate::Runner::poll_transmit) writes a frame:
//!   of a push queue's data the pushes, of the other queues' the answers, of
//!   the channels' other messages the control. The frame's header goes to the
//!   first data in it, or to the control of a frame without any.
//! - **Units.** A push's unit is the (swarm, unit) it is of, the unit's number
//!   [`ReadUnit::unit`](crate::ReadUnit::unit)'s; `Units` gives it the
//!   link's id, for as long as [`windows`](super::windows) keeps the unit.
//! - **Reports** ([`Obs::Report`]): the PUSH_READs taken since the tick before
//!   ([`crate::push_read`]), each unit by the same id. A unit without one is
//!   left out, as a unit the meter has no record of is.
//! - **Paths** ([`Windows::path`](super::windows::Windows::path)): the
//!   driver's reading of each peer's link
//!   ([`Runner::set_peer_path`](crate::Runner::set_peer_path)).
//! - **Unsent bytes** ([`Obs::Unsent`]): what the driver says its transports
//!   hold ([`Runner::set_peer_unsent`](crate::Runner::set_peer_unsent)).
//!
//! # When it reads
//!
//! At the runner's tick, before the swarms' checks, with the tick's reports and
//! paths, at every second tick
//! ([`Schedule`](crate::looped_meter::Schedule)). Its [`Ctx`] is a seed's: the
//! copies in effect (one before the first check), a copy's rate as the budget
//! takes it (a stream slot's times the streams), and whether a check has
//! lowered the measured budget. Of several swarms the node seeds it is the sum
//! of their copies at their mean rate, cut where one is. While every such swarm
//! is pinned or has no channel it doesn't read, and its reading stays the last;
//! so it does after a step back of the clock, until the clock is past where it
//! was and the runner ticks again.
//!
//! # What reads it
//!
//! With [`UploadMeterKind::Uplink`] a seed's measured budget: the reading in
//! place of `UploadInfo::seed_capacity`, with none of its bounds by what the
//! seed wrote, at most the capacity the driver knows
//! ([`Runner::set_upload_capacity`](crate::Runner::set_upload_capacity), the
//! node's own limit, which the meter can't see). The budget takes the runner's
//! own reading, as with [`UploadMeterKind::Main`],
//!
//! - before the first reading;
//! - while the node has another swarm that pushes (`PushMode::Hybrid`), one it
//!   seeds, as a broadcast's renditions are, or one it relays. The program
//!   knows one seed's copies: its hold counts at most one a present link, and
//!   no push the node relays, so it would pay for less than the budgets do,
//!   and two seeded swarms could go to a copy each;
//! - while the meter is blind (below).
//!
//! Nothing else reads it: admission, shedding, the first wave and its ramp, the
//! window, the answers and the held HAVEs take the runner's busy time and
//! delivered rates as without it. With [`UploadMeterKind::UplinkShadow`]
//! nothing reads it but whoever records it (`PushStats::upload_metered`).
//!
//! It draws no randomness, sets no timer, and sends nothing.
//!
//! # A budget it drives can lock
//!
//! Driving a budget is experimental until it is decided what the program reads
//! after a cut (crates/PLAN.md, Swarm, item 1). Of what it goes by then:
//!
//! - **The cut is any fall of the budget's target** past `OVER_BUDGET`
//!   (`Allocator::lowered`), for as long as the seed has the swarm: the
//!   reading's, and one by a higher bitrate, by the node's other pushes or,
//!   before the cut, by a lull of what the node carried (the cap is four times
//!   that), with the uplink as it was.
//! - **The copies are what the audience and the window take**, not what a
//!   reading paid for: at most the neighbours, and (the program) the present
//!   links. The seed of one viewer keeps one copy whatever it reads.
//!
//! After a cut a `U` over 2.5 times the hold reads the hold, which pays for the
//! copies in effect and no more. So the seed of a small audience keeps its
//! copies as the audience grows, where its uplink is over 2.5·(copies + ½)/0.7
//! copies' rates (5.4 at one copy, 12.5 at three) and it delivers no more than
//! it pushes (`dl`, answers included). A stream of variable bitrate loses
//! copies at its peaks, and in its lulls, where a copy's rate is small, the `U`
//! that would give them back is past 2.5 times the hold.
//!
//! # Where it is blind
//!
//! - **Reports.** A unit that one frame brought has no span, and a child
//!   reports none: so no unit of one chunk, which a media swarm signs under
//!   750 kbit/s nominal and of audio alone (strims-video's
//!   `UnitSigning::SMALL`). Nor any of a swarm of one stream: a child reports
//!   to a parent in two or more ([`crate::push_read`]).
//! - **Unsent levels.** A native node reads a TCP or WebSocket link's from the
//!   kernel, on Linux alone. Its data channels have one everywhere, as a
//!   browser's links do.
//!
//! Without reports no link counts: the program reads four times what the node
//! carried until a queue stands, and once cut the hold or `dl`. So the budget
//! grows unread, and after its cut no more. Without levels no queue stands, and
//! the units alone bound the reading. Without both nothing does, so a meter
//! none of whose links, since it joined, has had a level or a report of a unit
//! it was pushed drives nothing. (A level is the node's own reading. A report
//! is a neighbour's claim, and a lying one of a blind node's ends this. The
//! reading is then at most four times what the node carried, as is the runner's
//! own before its window's first cut, though that shrinks as its links' round
//! trips show a queue.)
//!
//! # A neighbour that lies
//!
//! [`program`](super::program) says what its reports can do. Its echoes, which
//! it can hold and not hasten:
//!
//! - **One low sensor vetoes a queue.** A neighbour that holds each echo for as
//!   long as a queue will take, and for that much less while one stands, has a
//!   round trip that stays at its base: a low sensor, with which the program
//!   makes no queue. One quiet neighbour is enough, whatever the others read:
//!   where there is a quiet link the program asks the quiet ones alone, and it
//!   needs only take no push to be one. (A link that joined while the queue
//!   stood, its base of the queue too, is a low sensor without a lie.) The
//!   reading is then what the units say, as far as they are reported within
//!   their second, else the cap before the cut and the hold after it, and never
//!   under `dl`: a budget too high for the uplink stays there. The runner's
//!   own queueing delay is a low quantile across the links
//!   ([`strims_base::path::aggregate`]), which one can't move.
//! - **A high one alone makes none.** Where every other link is pushed to, a
//!   quiet neighbour that holds its echoes past its base is the only sensor, and
//!   takes that test out. A queue still needs a second's unsent bytes, which the
//!   node reads itself, and the units' test.
//!
//! # Bounds
//!
//! A link a peer (its windows of about 10 KB and 3 KB of unit ids, both of fixed
//! bounds), and the node's windows (32 KB). A frame costs a pass over its
//! link's units for each push in it, a peer's unsent level a pass over the
//! links.

use std::collections::{BTreeMap, VecDeque};

use strims_base::path::PathReading;
use strims_base::time::{Duration, Time};

use super::UplinkMeter;
use super::windows::{PUSHED, SHARE};
use crate::meter_obs::{Class, Ctx, Obs, Role};
use crate::push_read::PushReadReport;
use crate::runner::{PeerKey, SwarmKey};
use crate::step_ring::step_of;

/// Which meter an adaptive seed's measured budget follows
/// ([`crate::Runner::set_upload_meter`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UploadMeterKind {
    /// The runner's: its busy time, and its links' delivered rates under a
    /// queue.
    #[default]
    Main,
    /// The [uplink meter](crate::uplink_meter), at a node with one hybrid
    /// swarm. Experimental: once a check lowered the budget, for whatever
    /// reason, the reading can hold it to the copies the audience took, and a
    /// seed on a fast uplink then keeps one or two as its audience grows
    /// ([`crate::uplink_meter::node`], "A budget it drives can lock").
    Uplink,
    /// The runner's, the uplink meter running beside it: its readings are
    /// recorded and decide nothing.
    UplinkShadow,
}

impl UploadMeterKind {
    /// Whether the uplink meter runs, which takes PUSH_READs
    /// ([`crate::Runner::set_push_read`]).
    pub fn runs_uplink(self) -> bool {
        self != UploadMeterKind::Main
    }

    /// Whether the seed's budget follows it.
    pub fn drives(self) -> bool {
        self == UploadMeterKind::Uplink
    }
}

/// What an adaptive seed's allocation spends of the uplink, for the meter's
/// [`Ctx`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SeedLoad {
    pub(crate) copies: usize,
    /// A copy's rate, bytes per second.
    pub(crate) copy_rate: f64,
    /// A check lowered the measured budget.
    pub(crate) lowered: bool,
    /// Since the stream's first chunk.
    pub(crate) elapsed: Duration,
}

impl SeedLoad {
    /// Both swarms' copies at their mean rate.
    pub(crate) fn and(self, o: SeedLoad) -> SeedLoad {
        let copies = self.copies.saturating_add(o.copies);
        let rate = self.copies as f64 * self.copy_rate + o.copies as f64 * o.copy_rate;
        SeedLoad {
            copies,
            copy_rate: rate / copies.max(1) as f64,
            lowered: self.lowered || o.lowered,
            elapsed: self.elapsed.max(o.elapsed),
        }
    }

    fn ctx(&self) -> Ctx {
        Ctx {
            role: Role::Seed,
            cut: self.lowered,
            copies: self.copies,
            copy_rate: self.copy_rate,
            elapsed: self.elapsed,
        }
    }
}

/// A unit pushed on a link: its swarm and number, the link's id for it, and
/// the step its last bytes were taken in.
#[derive(Clone, Copy, Debug)]
struct Interned {
    swarm: SwarmKey,
    unit: u32,
    id: u32,
    taken: i64,
}

/// A link's ids of the units pushed on it, which the meter's record of the
/// link keeps them by: those of the last second, [`PUSHED`] at most, of more
/// the latest first pushed. It forgets a unit as the record does, so a unit
/// has one id for as long as the record holds it, and an id one unit. Ids
/// count up, whatever they name.
#[derive(Clone, Debug, Default)]
struct Units {
    /// In the order of their first takes. Bound: [`PUSHED`].
    units: VecDeque<Interned>,
    next: u32,
}

impl Units {
    /// The id of `unit` of `swarm`, pushed in step `step`.
    fn pushed(&mut self, swarm: SwarmKey, unit: u32, step: i64) -> u32 {
        let first = step - SHARE;
        if let Some(u) = self.find(swarm, unit).filter(|u| u.taken >= first) {
            u.taken = step;
            return u.id;
        }
        self.units.retain(|u| u.taken >= first);
        if self.units.len() >= PUSHED {
            self.units.pop_front();
        }
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        self.units.push_back(Interned {
            swarm,
            unit,
            id,
            taken: step,
        });
        id
    }

    /// The id of `unit` of `swarm`, if it was pushed lately.
    fn id(&mut self, swarm: SwarmKey, unit: u32) -> Option<u32> {
        self.find(swarm, unit).map(|u| u.id)
    }

    fn find(&mut self, swarm: SwarmKey, unit: u32) -> Option<&mut Interned> {
        let mut units = self.units.iter_mut().rev();
        units.find(|u| u.swarm == swarm && u.unit == unit)
    }
}

/// A peer's link.
#[derive(Clone, Debug)]
struct Link {
    id: usize,
    units: Units,
    /// Its transport's unsent level was read last it was asked for.
    unsent: bool,
    /// It has had a level, or a report of a unit it was pushed.
    sensed: bool,
}

/// The meter of a node that seeds (see the [module docs](self)).
#[derive(Debug)]
pub(crate) struct NodeMeter {
    meter: UplinkMeter,
    /// Bound: one per peer of the runner.
    links: BTreeMap<PeerKey, Link>,
    /// The next link's id.
    next: usize,
    /// The newest step a push was taken in.
    step: i64,
    reading: Option<f64>,
}

impl NodeMeter {
    /// A meter whose links are `peers`.
    pub(crate) fn new(peers: impl Iterator<Item = PeerKey>) -> NodeMeter {
        let mut m = NodeMeter {
            meter: UplinkMeter::new(&[]),
            links: BTreeMap::new(),
            next: 0,
            step: i64::MIN,
            reading: None,
        };
        for peer in peers {
            m.add(peer);
        }
        m
    }

    /// The runner added `peer`.
    pub(crate) fn add(&mut self, peer: PeerKey) {
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        self.meter.add(id, true);
        self.links.insert(
            peer,
            Link {
                id,
                units: Units::default(),
                unsent: false,
                sensed: false,
            },
        );
    }

    /// The runner removed `peer`.
    pub(crate) fn remove(&mut self, now: Time, peer: PeerKey) {
        if let Some(l) = self.links.remove(&peer) {
            self.meter.remove(now, l.id);
        }
    }

    /// A frame to `peer` took `bytes` of `unit` of `swarm`, pushed.
    pub(crate) fn pushed(
        &mut self,
        now: Time,
        peer: PeerKey,
        (swarm, unit): (SwarmKey, u32),
        bytes: u64,
    ) {
        let Some(l) = self.links.get_mut(&peer) else {
            return;
        };
        // Takes count in time order, as the meter's do.
        self.step = self.step.max(step_of(now));
        let taken = Obs::Taken {
            link: l.id,
            bytes,
            class: Class::Push,
            unit: Some(l.units.pushed(swarm, unit, self.step)),
        };
        self.meter.observe(now, &taken);
    }

    /// A frame to `peer` took `bytes` of `class`, no push.
    pub(crate) fn took(&mut self, now: Time, peer: PeerKey, class: Class, bytes: u64) {
        if let Some(l) = self.links.get(&peer) {
            let taken = Obs::Taken {
                link: l.id,
                bytes,
                class,
                unit: None,
            };
            self.meter.observe(now, &taken);
        }
    }

    /// What `peer`'s transport holds unsent; `None` where nothing reads it. A
    /// link that never had a reading sends none, and one whose readings end a
    /// last 0.
    pub(crate) fn unsent(&mut self, now: Time, peer: PeerKey, bytes: Option<u64>) {
        let Some(l) = self.links.get_mut(&peer) else {
            return;
        };
        let was = std::mem::replace(&mut l.unsent, bytes.is_some());
        l.sensed |= l.unsent;
        if was || l.unsent {
            let unsent = Obs::Unsent {
                link: l.id,
                bytes: bytes.unwrap_or(0),
            };
            self.meter.observe(now, &unsent);
        }
    }

    /// A child's report, taken from a peer that may have gone since.
    pub(crate) fn report(&mut self, now: Time, r: &PushReadReport) {
        let Some(l) = self.links.get_mut(&r.peer) else {
            return;
        };
        let mut report = r.report();
        report
            .units
            .retain_mut(|u| match l.units.id(r.swarm, u.unit) {
                Some(id) => {
                    u.unit = id;
                    true
                }
                None => false,
            });
        if !report.units.is_empty() {
            l.sensed = true;
            let report = Obs::Report {
                link: l.id,
                report: &report,
            };
            self.meter.observe(now, &report);
        }
    }

    /// `peer`'s path as the driver measures it.
    pub(crate) fn path(&mut self, peer: PeerKey, reading: Option<PathReading>) {
        if let Some(l) = self.links.get(&peer) {
            self.meter.path(l.id, reading);
        }
    }

    /// Reads the uplink at the tick, if the schedule says so.
    pub(crate) fn read(&mut self, now: Time, load: &SeedLoad) {
        self.reading = self.meter.reading(now, &load.ctx());
    }

    /// The uplink as last read, bytes per second.
    pub(crate) fn reading(&self) -> Option<f64> {
        self.reading
    }

    /// The reading, unless the meter is blind: none of its links has had an
    /// unsent level, or a report that counted, since it joined.
    pub(crate) fn sighted(&self) -> Option<f64> {
        let sensed = self.links.values().any(|l| l.sensed);
        self.reading.filter(|_| sensed)
    }

    /// What a reading at `now` would read.
    #[cfg(test)]
    pub(crate) fn inputs(&mut self, now: Time, load: &SeedLoad) -> super::program::Inputs {
        let mut out = super::program::Inputs::default();
        let rule = super::program::UnitRule::Window;
        self.meter.windows.inputs(now, &load.ctx(), rule, &mut out);
        out
    }
}

#[cfg(test)]
#[path = "node_test.rs"]
mod tests;
