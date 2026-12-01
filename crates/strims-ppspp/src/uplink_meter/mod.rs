// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! An upload meter that reads a node's links ([`Obs`]): what it keeps of them
//! over time ([`windows`]) and the second looped net's program ([`program`])
//! computed over that as plain arithmetic, once a
//! [`PERIOD`](crate::looped_meter::PERIOD) ([`Schedule`]) as the net's meter
//! reads. The same observations give the same readings, bit for bit.
//!
//! The net reads the two units a link reported last, whatever their age, and
//! leaves out the link of a released one ([`UnitRule::Latest`]). The meter
//! reads those the node pushed in the second that the link's share of the
//! pushed bytes is of ([`UnitRule::Window`]), so that a burst's other units
//! count and an older burst's don't, and leaves out the released ones and the
//! one they waited for alone. Of those that count a link's lower bound is of the
//! two newest, as the net's is. Its hold is of the copies the budget pays for,
//! the net's of those of them that the present links can take. While the budget
//! is uncut, with no unit that counts, it reads its hold while the transports
//! are backlogged, where the net reads four times what the node carried.
//! [`windows`] says what it keeps of the units, [`program`] what they let a
//! lying neighbour do.
//!
//! [`node`] is the meter in a node whose capacity meter it is, one that
//! allocates the copies of its one hybrid swarm
//! ([`UploadMeterKind::Uplink`](crate::UploadMeterKind)): what a
//! [`Runner`](crate::Runner) feeds it.

pub mod node;
pub mod program;
pub mod windows;

use strims_base::math::exp2;
use strims_base::path::PathReading;
use strims_base::time::Time;
use strims_looped::Tokens;

use crate::looped_meter::{
    BINS, CATEGORICAL_FIELDS, F, KIND_BIN, KIND_LINK, KIND_QUERY, LINK_TOKENS, NUMERIC_FIELDS,
    Schedule, raw_field,
};
use crate::meter_obs::{Ctx, Obs};
use program::{Inputs, LINKS, Link, Trace, UNITS, Unit, UnitRule};
use windows::Windows;

const _: () = assert!(LINKS == LINK_TOKENS);

/// The uplink meter over a node's links. A reading between runs of the
/// program is the last run's, as
/// [`LoopedMeter`](crate::looped_meter::LoopedMeter)'s is.
#[derive(Debug)]
pub struct UplinkMeter {
    windows: Windows,
    schedule: Schedule,
    inputs: Inputs,
    trace: Option<Trace>,
    capacity: Option<f64>,
}

impl UplinkMeter {
    /// A meter of links 0 to `present.len() - 1`, each present or not as
    /// `present` says until an [`Obs::Present`] says otherwise. Neither an
    /// observation nor a reading allocates.
    pub fn new(present: &[bool]) -> Self {
        let mut windows = Windows::new();
        for (link, &present) in present.iter().enumerate() {
            windows.add(link, present);
        }
        UplinkMeter {
            windows,
            schedule: Schedule::default(),
            inputs: Inputs {
                links: Vec::with_capacity(LINKS),
                ..Inputs::default()
            },
            trace: None,
            capacity: None,
        }
    }

    /// Adds link `id`, unless there is one ([`Windows::add`]).
    pub fn add(&mut self, id: usize, present: bool) -> bool {
        self.windows.add(id, present)
    }

    /// Forgets link `id` at `now` ([`Windows::remove`]).
    pub fn remove(&mut self, now: Time, id: usize) {
        self.windows.remove(now, id);
    }

    pub fn observe(&mut self, now: Time, obs: &Obs<'_>) {
        self.windows.observe(now, obs);
    }

    /// Link `id`'s path as its owner measures it, in place of its own probes
    /// and echoes ([`Windows::path`]).
    pub fn path(&mut self, id: usize, reading: Option<PathReading>) {
        self.windows.path(id, reading);
    }

    /// The uplink, bytes per second: read at `now` if the schedule says so,
    /// else as last read; none where the reading isn't finite.
    pub fn reading(&mut self, now: Time, ctx: &Ctx) -> Option<f64> {
        if self.schedule.due(now) {
            self.windows
                .inputs(now, ctx, UnitRule::Window, &mut self.inputs);
            let trace = program::trace(&self.inputs);
            self.capacity = Some(exp2(trace.reading)).filter(|c| c.is_finite());
            self.trace = Some(trace);
        }
        self.capacity
    }

    /// What the last reading made of its inputs (none before the first).
    pub fn trace(&self) -> Option<&Trace> {
        self.trace.as_ref()
    }
}

impl Inputs {
    /// Sets the inputs to a reading's raw fields, its links as the tokens
    /// order them, with the units the tokens hold ([`UnitRule::Latest`]).
    pub fn set(&mut self, tokens: &Tokens<'_>) {
        let links = std::mem::take(&mut self.links);
        *self = Inputs {
            rule: UnitRule::Latest,
            links,
            ..Inputs::default()
        };
        self.links.clear();
        let mut bin = 0;
        let (numeric, _) = tokens.numeric.as_chunks::<NUMERIC_FIELDS>();
        let (categorical, _) = tokens.categorical.as_chunks::<CATEGORICAL_FIELDS>();
        for (fields, &[kind, _, cut]) in numeric.iter().zip(categorical) {
            let raw = |f| raw_field(fields, f);
            match kind {
                KIND_QUERY => {
                    self.copies = raw(F::QCopies);
                    self.copy_rate = raw(F::QCopyRate);
                    self.present = raw(F::QLinks);
                    self.cut = cut != 0;
                    self.push_1s = raw(F::QTakenPush1s);
                    self.taken_2s = raw(F::QTaken2s);
                    self.taken_10s = raw(F::QTaken10s);
                }
                KIND_LINK => {
                    let mut units = [Unit::default(); UNITS];
                    let [latest, earlier, ..] = &mut units;
                    *latest = Unit {
                        bytes: raw(F::LUnit0Bytes),
                        read_span: raw(F::LUnit0ReadSpan),
                    };
                    *earlier = Unit {
                        bytes: raw(F::LUnit1Bytes),
                        read_span: raw(F::LUnit1ReadSpan),
                    };
                    self.links.push(Link {
                        push_1s: raw(F::LTakenPush1s),
                        rtt: raw(F::LRtt),
                        base: raw(F::LBase),
                        echo_age: raw(F::LEchoAge),
                        units,
                    });
                }
                KIND_BIN => {
                    if bin == 0 {
                        self.unsent_newest = raw(F::BUnsentSum);
                    }
                    if bin + 1 == BINS {
                        self.unsent_oldest = raw(F::BUnsentSum);
                        self.taken_oldest =
                            raw(F::BTakenPush) + raw(F::BTakenAnswer) + raw(F::BTakenControl);
                    }
                    if let Some(links) = self.unsent_links.get_mut(bin) {
                        *links = raw(F::BUnsentLinks);
                    }
                    bin += 1;
                }
                _ => {}
            }
        }
    }
}
