// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The tokens a looped meter reads, dumped beside a run's logs for the
//! weights' authors (`meter_bench sim --dump-tokens`).
//!
//! The node under test feeds a [`Tokenizer`] of its own the observations
//! its meters get, and at each of its readings (every [`node::TICK`]) that
//! the looped meter's [`Schedule`] runs its net at (one a
//! [`PERIOD`](strims_ppspp::looped_meter::PERIOD): every second reading,
//! 0, 200, 400 ms, ...), takes the reading's tokens: those a `looped:`
//! meter in the same run reads, whichever meters run.
//!
//! # Format
//!
//! Three files in the run's directory:
//!
//! - `tokens.bin`: each reading's tokens in turn, its n × F numeric fields
//!   (token by token, each token's in schema order) as little-endian f64,
//!   then its n × C categorical fields as little-endian u32;
//! - `tokens.jsonl`: a line a reading,
//!   `{"t":..,"n":..,"numeric":..,"categorical":..,"truth":..}`: its time
//!   (µs, the bench's), its tokens, its two blocks' byte offsets in
//!   `tokens.bin`, and the truth the scorer pairs with it, the run's truth
//!   line's `cap` at the latest [`node::TICK`] at or before it (bytes per
//!   second; null before the first truth line, and where the truth is);
//! - `schema.json`: the schema the tokens follow ([`schema`]): F is its
//!   `numeric` names' count, C its `categorical` fields'.
//!
//! `hack/looped-meter/tokens.py` reads them.
//!
//! [`node::TICK`]: super::node::TICK

use std::io;
use std::path::Path;

use strims_base::time::Time;
use strims_ppspp::looped_meter::{Schedule, Tokenizer, schema};

use super::meters::{Ctx, Obs};
use super::node::TICK;

/// One reading's place in `tokens.bin`.
#[derive(Clone, Copy, Debug)]
struct Entry {
    t_us: i64,
    n: usize,
    numeric: usize,
    categorical: usize,
}

/// The node under test's tokens as its run goes.
#[derive(Debug)]
pub struct TokenDump {
    tokenizer: Tokenizer,
    schedule: Schedule,
    bin: Vec<u8>,
    entries: Vec<Entry>,
}

impl TokenDump {
    /// A dump of the tokens over links present at the start as `present`
    /// says.
    pub fn new(present: &[bool]) -> TokenDump {
        TokenDump {
            tokenizer: Tokenizer::new(present),
            schedule: Schedule::default(),
            bin: Vec::new(),
            entries: Vec::new(),
        }
    }

    pub fn observe(&mut self, now: Time, obs: &Obs<'_>) {
        self.tokenizer.observe(now, obs);
    }

    /// The node's reading at `now`, `t_us` in the bench's time: takes its
    /// tokens if the schedule runs the net at it.
    pub fn reading(&mut self, now: Time, t_us: i64, ctx: &Ctx) {
        if !self.schedule.due(now) {
            return;
        }
        let tokens = self.tokenizer.tokens(now, ctx);
        let numeric = self.bin.len();
        for x in tokens.numeric {
            self.bin.extend_from_slice(&x.to_le_bytes());
        }
        let categorical = self.bin.len();
        for v in tokens.categorical {
            self.bin.extend_from_slice(&v.to_le_bytes());
        }
        self.entries.push(Entry {
            t_us,
            n: tokens.n,
            numeric,
            categorical,
        });
    }

    /// The dump's files, each reading's truth from `truth` (the truth at a
    /// tick, µs in the bench's time).
    pub fn finish(self, truth: impl Fn(i64) -> Option<u64>) -> Dumped {
        let tick = TICK.as_micros();
        let mut index = String::new();
        for e in &self.entries {
            let at = e.t_us.div_euclid(tick) * tick;
            let cap = if at >= tick { truth(at) } else { None };
            index.push_str(&format!(
                r#"{{"t":{},"n":{},"numeric":{},"categorical":{},"truth":{}}}"#,
                e.t_us,
                e.n,
                e.numeric,
                e.categorical,
                cap.map_or("null".to_owned(), |c| c.to_string()),
            ));
            index.push('\n');
        }
        Dumped {
            bin: self.bin,
            index,
        }
    }
}

/// A run's dumped tokens (see the [module docs](self)).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dumped {
    /// `tokens.bin`.
    pub bin: Vec<u8>,
    /// `tokens.jsonl`.
    pub index: String,
}

impl Dumped {
    /// Writes `tokens.bin`, `tokens.jsonl` and `schema.json` into `dir`.
    pub fn write(&self, dir: &Path) -> io::Result<()> {
        std::fs::write(dir.join("tokens.bin"), &self.bin)?;
        std::fs::write(dir.join("tokens.jsonl"), &self.index)?;
        let mut s = schema();
        s.push('\n');
        std::fs::write(dir.join("schema.json"), s)
    }
}
