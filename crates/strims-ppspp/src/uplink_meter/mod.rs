// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! An upload meter that reads a node's links ([`Obs`]): the second looped
//! net's program ([`program`]) computed as plain arithmetic over the
//! tokenizer's raw fields ([`Tokenizer`]), once a
//! [`PERIOD`](crate::looped_meter::PERIOD) ([`Schedule`]) as the net's meter
//! reads. The same observations give the same readings, bit for bit.

pub mod program;

use strims_base::math::exp2;
use strims_base::time::Time;
use strims_looped::Tokens;

use crate::looped_meter::{
    BINS, CATEGORICAL_FIELDS, F, KIND_BIN, KIND_LINK, KIND_QUERY, LINK_TOKENS, NUMERIC_FIELDS,
    Schedule, Tokenizer, raw_field,
};
use crate::meter_obs::{Ctx, Obs};
use program::{Inputs, LINKS, Link, Trace, Unit};

const _: () = assert!(LINKS == LINK_TOKENS);

/// The uplink meter over a node's links. A reading between runs of the
/// program is the last run's, as
/// [`LoopedMeter`](crate::looped_meter::LoopedMeter)'s is.
#[derive(Debug)]
pub struct UplinkMeter {
    tokenizer: Tokenizer,
    schedule: Schedule,
    inputs: Inputs,
    trace: Option<Trace>,
    capacity: Option<f64>,
}

impl UplinkMeter {
    /// A meter for `present.len()` links ([`Tokenizer::new`]). A reading
    /// allocates nothing.
    pub fn new(present: &[bool]) -> Self {
        UplinkMeter {
            tokenizer: Tokenizer::new(present),
            schedule: Schedule::default(),
            inputs: Inputs {
                links: Vec::with_capacity(LINKS),
                ..Inputs::default()
            },
            trace: None,
            capacity: None,
        }
    }

    pub fn observe(&mut self, now: Time, obs: &Obs<'_>) {
        self.tokenizer.observe(now, obs);
    }

    /// The uplink, bytes per second: read at `now` if the schedule says so,
    /// else as last read; none where the reading isn't finite.
    pub fn reading(&mut self, now: Time, ctx: &Ctx) -> Option<f64> {
        if self.schedule.due(now) {
            let tokens = self.tokenizer.tokens(now, ctx);
            self.inputs.set(&tokens);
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
    /// order them.
    pub fn set(&mut self, tokens: &Tokens<'_>) {
        let links = std::mem::take(&mut self.links);
        *self = Inputs {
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
                KIND_LINK => self.links.push(Link {
                    push_1s: raw(F::LTakenPush1s),
                    rtt: raw(F::LRtt),
                    base: raw(F::LBase),
                    echo_age: raw(F::LEchoAge),
                    units: [
                        Unit {
                            bytes: raw(F::LUnit0Bytes),
                            read_span: raw(F::LUnit0ReadSpan),
                        },
                        Unit {
                            bytes: raw(F::LUnit1Bytes),
                            read_span: raw(F::LUnit1ReadSpan),
                        },
                    ],
                }),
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
