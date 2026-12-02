// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Replays of one node's extracted meter inputs
//! ([`crate::meter_capture::extract`]) through candidate meters
//! ([`strims_ppspp::candidate_meter`]), for hack/meter-corpus's scorer
//! (`meter_bench inputs`).
//!
//! # Candidates
//!
//! [`candidate`] makes a meter by its name: a reference's, or one of
//! [`strims_ppspp::candidate_meter::registry`], where candidates are named.
//! A candidate's replay ([`replay`]) writes one line a
//! [`MeterInput::Tick`], in order: its reading in bytes per second, as Rust
//! prints the f64, or `null` for none or one that isn't finite.
//!
//! The names here: `main`, the busy time's meter as the node's relays take it
//! (`meter_samples.capacity_bps`: what it last answered the schedulers), and
//! `uplink`, the uplink meter's program, which reads only where the node has
//! an adaptive seed's budget.
//!
//! # Blind replays
//!
//! A blind replay is of the node as a driver that reads no unsent levels
//! would have logged it: no [`MeterInput::Unsent`], and every tick's
//! [`reads_unsent`](strims_ppspp::meter_log::MeterTick::reads_unsent) false.
//!
//! # The references
//!
//! [`reference()`] writes what a candidate is put beside and what a scorer
//! takes of the node's records, in the records' order:
//!
//! - `I <at ns> <main>` at each [`MeterInput::Info`] whose answer differs from
//!   the one before, the first among them: `main`'s answer there, or `null`;
//! - `T <at ns> <swarms> <seed> <forwards> <uplink> <offset>` at each tick:
//!   the hybrid swarms with channels, whether the node seeds one, whether it
//!   has a child in one it doesn't seed (each 0 or 1), `uplink`'s reading, and
//!   the tick's byte offset in the unpacked capture: cut there, the capture
//!   holds the ticks before it and nothing of it.

use std::io::{self, Write};

use strims_base::time::Time;
use strims_ppspp::candidate_meter::{CandidateMeter, registry};
use strims_ppspp::meter_log::{MeterInput, MeterRecord, MeterReplay};

use crate::meter_capture;

/// The busy time's meter, whose reading is its latest answer to the
/// schedulers.
struct Main {
    replay: MeterReplay,
    capacity: Option<f64>,
}

impl Main {
    fn new() -> Main {
        Main {
            replay: MeterReplay::busy(),
            capacity: None,
        }
    }
}

impl CandidateMeter for Main {
    fn input(&mut self, at: Time, input: &MeterInput) {
        if let Some(read) = self.replay.apply(&record(at, input)) {
            self.capacity = read.relay_capacity();
        }
    }

    fn reading(&mut self, _: Time) -> Option<f64> {
        self.capacity
    }
}

/// The uplink meter's program ([`strims_ppspp::uplink_meter`]) on any node.
struct Uplink(MeterReplay);

impl CandidateMeter for Uplink {
    fn input(&mut self, at: Time, input: &MeterInput) {
        self.0.apply(&record(at, input));
    }

    fn reading(&mut self, _: Time) -> Option<f64> {
        self.0.uplink_capacity()
    }
}

fn record(at: Time, input: &MeterInput) -> MeterRecord {
    MeterRecord {
        at,
        input: input.clone(),
        read: None,
    }
}

/// A new meter of one node, by `name`.
pub fn candidate(name: &str) -> Result<Box<dyn CandidateMeter>, String> {
    match name {
        "main" => Ok(Box::new(Main::new())),
        "uplink" => Ok(Box::new(Uplink(MeterReplay::uplink()))),
        _ => registry::candidate(name).ok_or_else(|| format!("{name}: no candidate meter")),
    }
}

/// `r` as a blind replay takes it: `None` where it doesn't.
fn blinded(mut r: MeterRecord) -> Option<MeterRecord> {
    match &mut r.input {
        MeterInput::Unsent { .. } => return None,
        MeterInput::Tick(t) => t.reads_unsent = false,
        _ => {}
    }
    Some(r)
}

/// A line's reading.
fn num(x: Option<f64>) -> String {
    x.filter(|x| x.is_finite())
        .map_or_else(|| "null".to_owned(), |x| x.to_string())
}

fn out(w: &mut impl Write, line: std::fmt::Arguments<'_>) -> Result<(), String> {
    writeln!(w, "{line}").map_err(|e: io::Error| e.to_string())
}

/// Replays the unpacked capture `source` into `meter`, `blind` or not, and
/// writes its readings to `w` (see the module docs). A capture that ends inside
/// a record is replayed as far as it goes.
pub fn replay(
    source: impl io::Read,
    blind: bool,
    meter: &mut dyn CandidateMeter,
    w: &mut impl Write,
) -> Result<(), String> {
    meter_capture::read_from(source, |_, r| {
        let Some(r) = (if blind { blinded(r) } else { Some(r) }) else {
            return Ok(());
        };
        meter.input(r.at, &r.input);
        if matches!(r.input, MeterInput::Tick(_)) {
            let reading = meter.reading(r.at);
            out(w, format_args!("{}", num(reading)))?;
        }
        Ok(())
    })?;
    w.flush().map_err(|e| e.to_string())
}

/// Writes the references of the unpacked capture `source`, `blind` or not, to
/// `w` (see the module docs).
pub fn reference(source: impl io::Read, blind: bool, w: &mut impl Write) -> Result<(), String> {
    let mut main = Main::new();
    let mut uplink = Uplink(MeterReplay::uplink());
    let mut told = None;
    meter_capture::read_from(source, |offset, r| {
        let Some(r) = (if blind { blinded(r) } else { Some(r) }) else {
            return Ok(());
        };
        main.input(r.at, &r.input);
        uplink.input(r.at, &r.input);
        let at = r.at.unix_nanos();
        match &r.input {
            MeterInput::Info => {
                let answer = num(main.reading(r.at));
                if told.as_ref() != Some(&answer) {
                    out(w, format_args!("I {at} {answer}"))?;
                    told = Some(answer);
                }
            }
            MeterInput::Tick(t) => {
                let seeds = t.swarms.iter().any(|s| s.seed);
                let forwards = t
                    .swarms
                    .iter()
                    .any(|s| !s.seed && s.children.iter().any(|&c| c > 0));
                out(
                    w,
                    format_args!(
                        "T {at} {} {} {} {} {offset}",
                        t.swarms.len(),
                        u8::from(seeds),
                        u8::from(forwards),
                        num(uplink.reading(r.at))
                    ),
                )?;
            }
            _ => {}
        }
        Ok(())
    })?;
    w.flush().map_err(|e| e.to_string())
}
