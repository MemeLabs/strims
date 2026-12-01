// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! An upload meter that reads a node's links ([`Obs`]) through a looped
//! transformer of hand-written weights ([`strims_looped`]): [`Tokenizer`]
//! turns the observations into tokens, [`LoopedMeter`] runs a net over them
//! once a [`PERIOD`] ([`Schedule`]) and reads its first output as the
//! uplink.
//!
//! # Tokens
//!
//! The tokenizer holds no meter algorithm: a token carries raw fields, plain
//! sums, maxima and counts over fixed bins, spans between two recorded
//! times and the links' [`PathMeter`] readings, and the net does the rest.
//! A reading at `now` ([`Tokenizer::tokens`]) gives, in order:
//!
//! - **query**, token 0: the policy's [`Ctx`] (copies, a copy's rate, the
//!   elapsed time), the links present, the bytes the links took by class
//!   (push, answer, control, and the three summed) over the last 0.2, 1, 2
//!   and 10 s, the bytes the transports wrote ([`Obs::Wrote`], at their
//!   completion) over the same spans, and the unsent bytes now over every
//!   link;
//! - **link**, up to [`LINK_TOKENS`] of the present links, the most bytes
//!   taken (every class) over the last 2 s first, ties by link index: its
//!   path reading (the latest round trip, the base, the recent minimum, the
//!   delivery rate, the bytes queued and the latest echo's age), its unsent
//!   bytes now and their most over the last 1 s and now, the bytes it took
//!   by class over the last 0.2 and 1 s, its latest [`Report`]'s bytes and
//!   span (`to_us − from_us`), and for its last two reported units (the
//!   latest first) the frames, the bytes, the neighbour's span from its
//!   first read to its last (in its own clock, so its offset cancels) and
//!   the node's own span from the unit's first push or answer frame taken
//!   on the link to its last (0 for a unit past the last [`UNIT_SPANS`] it
//!   took). A change of the link's presence clears its report, its units
//!   and its current unsent bytes, and keeps its path reading, which its
//!   echo's age dates, and its windows (`l_unsent_max_1s` is one over its
//!   rows, so it can span a rejoin);
//! - **bin**, [`BINS`] of them over the last 2 s, the latest first (see
//!   Windows for their bounds): its start relative to now, the
//!   bytes queued, taken by class, written and dropped over every link in
//!   it, the probes sent and echoes returned in it, and at its end the
//!   unsent bytes' sum and most over the links and the links with any.
//!
//! Every token has every field ([`schema`] names them, units and all), a
//! field that doesn't apply to its kind 0. Each numeric field comes as its
//! raw value v and, next to it, lg(v) = log₂(1 + v) by [`strims_looped::log2`]
//! (−log₂(1 − v) below 0, so a peer's backward span stays finite). Times
//! and spans are seconds, sizes bytes, rates bytes per second. The
//! categorical fields are the token's kind (query, link, bin) and the
//! query's role (seed, relay) and cut (no, yes), 0 on the other tokens.
//!
//! # Windows
//!
//! Every window is summed from steps of [`STEP`] on the clock's grid, step j
//! covering [j·STEP, (j+1)·STEP), and a reading's windows end at the grid
//! point g at or before `now` (now itself, on the grid): a window of span s
//! covers [g − s, g), bin k [g − (k+1)·[`BIN`], g − k·[`BIN`]). A reading
//! counts every observation before g and none at or after it, so an
//! observation at a reading's instant counts in the next reading's windows
//! whether it came before the reading or after, and a node whose writes
//! fall on the readings' instants loses none of them. A level (a link's
//! unsent bytes) holds from its sample to the next, or to a change of the
//! link's presence (a departure or a join), which sets it to 0; "now"
//! fields (the links' unsent bytes, their path readings, their reports) are
//! as of the latest observation. Observations come in time order; one
//! earlier than an observation before it counts at the later one's step.
//!
//! # Cost
//!
//! A reading is at most [`MAX_TOKENS`] tokens, and a net that may run is
//! one whose [`Net::flops`] there is at most [`MAX_FLOPS_PER_READING`]. The
//! tokenizer's own work (a pass over the windows' steps and a log₂ per
//! field) is a few hundred thousand operations a reading at most; its memory
//! is fixed per link and per node ([`STEP`]'s rows over 2 s and 10 s), and
//! after its construction neither it nor the meter allocates.

use std::collections::VecDeque;

use strims_base::path::PathMeter;
use strims_base::time::{Duration, Time};
use strims_looped::{Net, Runner, Tokens, exp2, log2};

use crate::meter_obs::{Class, Ctx, Obs, Report, Role};

/// The schema's name: a weights file names the schema it was written for
/// in its `meta.schema` ([`Net::meta`]), and [`check`] refuses another.
pub const SCHEMA_ID: &str = "strims-looped-meter/2";
/// How often [`LoopedMeter`] runs its net ([`Schedule`]): at every second
/// reading of a node that reads every 100 ms, so its shortest windows
/// (200 ms) tile the time between runs.
pub const PERIOD: Duration = Duration::from_millis(200);
/// The most a net may cost a reading. An upload meter may take 2 % of one
/// browser core: at five readings a second ([`PERIOD`]) that is 4 ms a
/// reading, and strims-looped built at opt-level 3 runs about 5 GFLOP/s on
/// the slower of the browsers' wasm engines, so 20 MFLOP.
pub const MAX_FLOPS_PER_READING: u64 = 20_000_000;
/// The most link tokens a reading carries.
pub const LINK_TOKENS: usize = 24;
/// The bin tokens a reading carries ...
pub const BINS: usize = 20;
/// ... each this long.
pub const BIN: Duration = Duration::from_millis(100);
/// The most tokens a reading carries: the query, the links and the bins.
pub const MAX_TOKENS: usize = 1 + LINK_TOKENS + BINS;
/// The grid every window is summed on.
pub const STEP: Duration = Duration::from_millis(10);

const STEP_NS: i64 = STEP.as_nanos();
const BIN_STEPS: i64 = BIN.as_nanos() / STEP_NS;
/// The query's spans in steps: 0.2, 1, 2 and 10 s.
const SPANS: [i64; 4] = [20, 100, 200, 1000];
/// A link's spans in steps: 0.2 and 1 s.
const LINK_SPANS: [i64; 2] = [20, 100];
/// The span links are ranked over and their rows kept for, 2 s.
const LINK_STEPS: i64 = 200;
/// The span the node's rows are kept for, 10 s.
const NODE_STEPS: i64 = 1000;
/// The span of a link's most unsent bytes, 1 s.
const UNSENT_STEPS: i64 = 100;
/// The units a link keeps the first and last frames taken of, the last
/// this many it took a push or answer frame of: a reported unit's taken
/// span is 0 once this many later units have had one taken on the link.
pub const UNIT_SPANS: usize = 32;

/// The categorical fields and their values, in order.
pub const CATEGORICAL: [(&str, &[&str]); 3] = [
    ("kind", &["query", "link", "bin"]),
    ("role", &["seed", "relay"]),
    ("cut", &["no", "yes"]),
];
pub(crate) const KIND_QUERY: u32 = 0;
pub(crate) const KIND_LINK: u32 = 1;
pub(crate) const KIND_BIN: u32 = 2;

macro_rules! fields {
    ($($id:ident: $name:literal $unit:literal,)*) => {
        /// A raw numeric field, in schema order.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(usize)]
        pub(crate) enum F { $($id,)* }

        /// Each raw field's name and unit, in schema order.
        const RAW: &[(&str, &str)] = &[$(($name, $unit),)*];
    };
}

fields! {
    QCopies: "q_copies" "count",
    QCopyRate: "q_copy_rate" "B/s",
    QElapsed: "q_elapsed" "s",
    QLinks: "q_links" "count",
    QTakenPush200ms: "q_taken_push_200ms" "B",
    QTakenAnswer200ms: "q_taken_answer_200ms" "B",
    QTakenControl200ms: "q_taken_control_200ms" "B",
    QTaken200ms: "q_taken_200ms" "B",
    QTakenPush1s: "q_taken_push_1s" "B",
    QTakenAnswer1s: "q_taken_answer_1s" "B",
    QTakenControl1s: "q_taken_control_1s" "B",
    QTaken1s: "q_taken_1s" "B",
    QTakenPush2s: "q_taken_push_2s" "B",
    QTakenAnswer2s: "q_taken_answer_2s" "B",
    QTakenControl2s: "q_taken_control_2s" "B",
    QTaken2s: "q_taken_2s" "B",
    QTakenPush10s: "q_taken_push_10s" "B",
    QTakenAnswer10s: "q_taken_answer_10s" "B",
    QTakenControl10s: "q_taken_control_10s" "B",
    QTaken10s: "q_taken_10s" "B",
    QWrote200ms: "q_wrote_200ms" "B",
    QWrote1s: "q_wrote_1s" "B",
    QWrote2s: "q_wrote_2s" "B",
    QWrote10s: "q_wrote_10s" "B",
    QUnsent: "q_unsent" "B",
    LRtt: "l_rtt" "s",
    LBase: "l_base" "s",
    LRecentMin: "l_recent_min" "s",
    LRate: "l_rate" "B/s",
    LQueued: "l_queued" "B",
    LEchoAge: "l_echo_age" "s",
    LUnsent: "l_unsent" "B",
    LUnsentMax1s: "l_unsent_max_1s" "B",
    LTakenPush200ms: "l_taken_push_200ms" "B",
    LTakenAnswer200ms: "l_taken_answer_200ms" "B",
    LTakenControl200ms: "l_taken_control_200ms" "B",
    LTakenPush1s: "l_taken_push_1s" "B",
    LTakenAnswer1s: "l_taken_answer_1s" "B",
    LTakenControl1s: "l_taken_control_1s" "B",
    LReportBytes: "l_report_bytes" "B",
    LReportSpan: "l_report_span" "s",
    LUnit0Frames: "l_unit0_frames" "count",
    LUnit0Bytes: "l_unit0_bytes" "B",
    LUnit0ReadSpan: "l_unit0_read_span" "s",
    LUnit0TakenSpan: "l_unit0_taken_span" "s",
    LUnit1Frames: "l_unit1_frames" "count",
    LUnit1Bytes: "l_unit1_bytes" "B",
    LUnit1ReadSpan: "l_unit1_read_span" "s",
    LUnit1TakenSpan: "l_unit1_taken_span" "s",
    BStart: "b_start" "s",
    BQueued: "b_queued" "B",
    BTakenPush: "b_taken_push" "B",
    BTakenAnswer: "b_taken_answer" "B",
    BTakenControl: "b_taken_control" "B",
    BWrote: "b_wrote" "B",
    BDropped: "b_dropped" "B",
    BProbes: "b_probes" "count",
    BEchoes: "b_echoes" "count",
    BUnsentSum: "b_unsent_sum" "B",
    BUnsentMax: "b_unsent_max" "B",
    BUnsentLinks: "b_unsent_links" "count",
}

/// Raw fields a token carries.
const RAW_FIELDS: usize = RAW.len();
/// Numeric fields a token carries: each raw field and its lg.
pub const NUMERIC_FIELDS: usize = 2 * RAW_FIELDS;
/// Categorical fields a token carries.
pub const CATEGORICAL_FIELDS: usize = CATEGORICAL.len();

/// The query's taken fields by span, then class (push, answer, control,
/// all three), and its written fields by span.
const Q_TAKEN: [[F; 4]; 4] = [
    [
        F::QTakenPush200ms,
        F::QTakenAnswer200ms,
        F::QTakenControl200ms,
        F::QTaken200ms,
    ],
    [
        F::QTakenPush1s,
        F::QTakenAnswer1s,
        F::QTakenControl1s,
        F::QTaken1s,
    ],
    [
        F::QTakenPush2s,
        F::QTakenAnswer2s,
        F::QTakenControl2s,
        F::QTaken2s,
    ],
    [
        F::QTakenPush10s,
        F::QTakenAnswer10s,
        F::QTakenControl10s,
        F::QTaken10s,
    ],
];
const Q_WROTE: [F; 4] = [F::QWrote200ms, F::QWrote1s, F::QWrote2s, F::QWrote10s];
/// A link's taken fields by span, then class.
const L_TAKEN: [[F; 3]; 2] = [
    [
        F::LTakenPush200ms,
        F::LTakenAnswer200ms,
        F::LTakenControl200ms,
    ],
    [F::LTakenPush1s, F::LTakenAnswer1s, F::LTakenControl1s],
];
/// A link's unit fields by unit (the latest first): frames, bytes, read
/// span, taken span.
const L_UNITS: [[F; 4]; 2] = [
    [
        F::LUnit0Frames,
        F::LUnit0Bytes,
        F::LUnit0ReadSpan,
        F::LUnit0TakenSpan,
    ],
    [
        F::LUnit1Frames,
        F::LUnit1Bytes,
        F::LUnit1ReadSpan,
        F::LUnit1TakenSpan,
    ],
];

/// The schema the tokens follow, as JSON: its id, the reading period and
/// the FLOP cap, the grid, the groups in token order with their caps, the
/// numeric fields' names and units in order (each raw field, then its lg,
/// `<name>_lg`, in `lg <unit>`), and the categorical fields with their
/// values.
pub fn schema() -> String {
    let quote = |s: &str| format!("\"{s}\"");
    let mut names = Vec::with_capacity(NUMERIC_FIELDS);
    let mut units = Vec::with_capacity(NUMERIC_FIELDS);
    for &(name, unit) in RAW {
        names.push(quote(name));
        names.push(quote(&format!("{name}_lg")));
        units.push(quote(unit));
        units.push(quote(&format!("lg {unit}")));
    }
    let categorical: Vec<String> = CATEGORICAL
        .iter()
        .map(|(name, values)| {
            let values: Vec<String> = values.iter().map(|v| quote(v)).collect();
            format!(r#"{{"name":"{name}","values":[{}]}}"#, values.join(","))
        })
        .collect();
    format!(
        concat!(
            r#"{{"id":"{id}","period_ms":{period},"max_flops":{flops},"max_tokens":{max},"#,
            r#""step_ms":{step},"groups":[{{"kind":"query","cap":1}},"#,
            r#"{{"kind":"link","cap":{links},"order":"bytes taken over the last 2 s, most first, ties by link index"}},"#,
            r#"{{"kind":"bin","cap":{bins},"width_ms":{bin}}}],"#,
            r#""numeric":[{names}],"units":[{units}],"categorical":[{cat}]}}"#
        ),
        id = SCHEMA_ID,
        period = PERIOD.as_millis(),
        flops = MAX_FLOPS_PER_READING,
        max = MAX_TOKENS,
        step = STEP.as_millis(),
        links = LINK_TOKENS,
        bins = BINS,
        bin = BIN.as_millis(),
        names = names.join(","),
        units = units.join(","),
        cat = categorical.join(","),
    )
}

/// The index of a numeric field in a token, `None` for a name the schema
/// doesn't have.
pub fn numeric_field(name: &str) -> Option<usize> {
    RAW.iter().enumerate().find_map(|(i, &(raw, _))| {
        if name == raw {
            Some(2 * i)
        } else if name.strip_suffix("_lg") == Some(raw) {
            Some(2 * i + 1)
        } else {
            None
        }
    })
}

/// lg(v) = log₂(1 + v), and −log₂(1 − v) below 0.
pub fn lg(v: f64) -> f64 {
    if v < 0.0 {
        -log2(1.0 - v)
    } else {
        log2(1.0 + v)
    }
}

/// The step that holds `t`: step j covers [j·STEP, (j+1)·STEP).
fn step_of(t: Time) -> i64 {
    t.unix_nanos().div_euclid(STEP_NS)
}

fn secs(d: Duration) -> f64 {
    d.as_secs_f64()
}

fn span_us(from: i64, to: i64) -> f64 {
    to.saturating_sub(from) as f64 / 1e6
}

/// Rows of K counters, one a step, over the last `rows.len()` steps: the
/// windows' and the step being filled.
#[derive(Clone, Debug)]
struct Ring<const K: usize> {
    rows: Vec<[u64; K]>,
    /// The newest row's step; `None` before the first.
    head: Option<i64>,
}

impl<const K: usize> Ring<K> {
    fn new(steps: i64) -> Self {
        Ring {
            rows: vec![[0; K]; steps.max(1) as usize],
            head: None,
        }
    }

    fn len(&self) -> i64 {
        self.rows.len() as i64
    }

    fn slot(&self, step: i64) -> usize {
        step.rem_euclid(self.len()) as usize
    }

    /// Opens every row up to `step` as `init`, and returns the newest row's
    /// step: `step`, or the newest's if it is later.
    fn advance(&mut self, step: i64, init: [u64; K]) -> i64 {
        match self.head {
            Some(head) if step <= head => head,
            Some(head) if step - head < self.len() => {
                for s in head + 1..=step {
                    let i = self.slot(s);
                    if let Some(row) = self.rows.get_mut(i) {
                        *row = init;
                    }
                }
                self.head = Some(step);
                step
            }
            _ => {
                self.rows.fill(init);
                self.head = Some(step);
                step
            }
        }
    }

    /// The newest row.
    fn head_mut(&mut self) -> Option<&mut [u64; K]> {
        let i = self.slot(self.head?);
        self.rows.get_mut(i)
    }

    /// The row of `step`, `None` outside the ring.
    fn get(&self, step: i64) -> Option<&[u64; K]> {
        let head = self.head?;
        if step > head || head - step >= self.len() {
            return None;
        }
        self.rows.get(self.slot(step))
    }

    /// Column `col` summed over steps `from..=to`.
    fn sum(&self, col: usize, from: i64, to: i64) -> u64 {
        (from..=to)
            .filter_map(|s| self.get(s)?.get(col).copied())
            .fold(0, u64::saturating_add)
    }

    /// Column `col`'s most over steps `from..=to`.
    fn max(&self, col: usize, from: i64, to: i64) -> u64 {
        (from..=to)
            .filter_map(|s| self.get(s)?.get(col).copied())
            .max()
            .unwrap_or(0)
    }
}

// The node's row: counters over every link, then the unsent levels at the
// step's end (after its last sample or change of a link's presence).
const N_QUEUED: usize = 0;
const N_TAKEN: [usize; 3] = [1, 2, 3];
const N_WROTE: usize = 4;
const N_DROPPED: usize = 5;
const N_PROBES: usize = 6;
const N_ECHOES: usize = 7;
const N_UNSENT_SUM: usize = 8;
const N_UNSENT_MAX: usize = 9;
const N_UNSENT_LINKS: usize = 10;
const N_COLS: usize = 11;

// A link's row: its bytes taken by class and all told, and its most unsent
// bytes in the step (from the level it opened at).
const L_COL_TAKEN: [usize; 3] = [0, 1, 2];
const L_COL_ALL: usize = 3;
const L_COL_UNSENT: usize = 4;
const L_COLS: usize = 5;

fn class_col(class: Class) -> Option<usize> {
    match class {
        Class::Push => Some(0),
        Class::Answer => Some(1),
        Class::Control => Some(2),
        Class::Probe | Class::Pad => None,
    }
}

/// A reported unit's fields.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct UnitFields {
    frames: f64,
    bytes: f64,
    read_span: f64,
    taken_span: f64,
}

#[derive(Clone, Debug)]
struct LinkState {
    present: bool,
    path: PathMeter,
    unsent: u64,
    rows: Ring<L_COLS>,
    /// The latest report's bytes and span.
    report: (f64, f64),
    /// The last two reported units, the latest first.
    units: [UnitFields; 2],
    /// The first and last push or answer frame taken of the units taken
    /// latest, oldest first. Bound: [`UNIT_SPANS`].
    spans: VecDeque<(u32, Time, Time)>,
}

impl LinkState {
    fn new(present: bool) -> Self {
        LinkState {
            present,
            path: PathMeter::new(),
            unsent: 0,
            rows: Ring::new(LINK_STEPS + 1),
            report: (0.0, 0.0),
            units: [UnitFields::default(); 2],
            spans: VecDeque::with_capacity(UNIT_SPANS),
        }
    }

    fn init(&self) -> [u64; L_COLS] {
        let mut row = [0; L_COLS];
        if let Some(u) = row.get_mut(L_COL_UNSENT) {
            *u = self.unsent;
        }
        row
    }

    fn advance(&mut self, step: i64) {
        let init = self.init();
        self.rows.advance(step, init);
    }

    fn took(&mut self, unit: u32, now: Time) {
        if let Some(s) = self.spans.iter_mut().rev().find(|s| s.0 == unit) {
            s.2 = now;
            return;
        }
        if self.spans.len() >= UNIT_SPANS {
            self.spans.pop_front();
        }
        self.spans.push_back((unit, now, now));
    }

    /// Starts the link's report and units afresh at a change of its
    /// presence, a new session's, and sets its unsent level to 0 until its
    /// next sample ([`Obs::Unsent`]), as a transport that closes may sample
    /// no 0. The next reading's `b_unsent_*` drop by a level cleared, which a
    /// consumer that takes a drop in unsent bytes as delivered reads as
    /// delivered bytes: the integration counts them as dropped, or the
    /// producer sends their [`Obs::Dropped`]. The link's path measure stays:
    /// its probes and echoes carry one prober's nonces for the tokenizer's
    /// life, its base is the path's, and `l_echo_age` dates its reading. Its
    /// rows stay too, windows over time. Returns whether the level changed.
    fn set_present(&mut self, present: bool) -> bool {
        if present == self.present {
            return false;
        }
        self.present = present;
        self.report = (0.0, 0.0);
        self.units = [UnitFields::default(); 2];
        self.spans.clear();
        std::mem::take(&mut self.unsent) != 0
    }

    fn report(&mut self, r: &Report) {
        self.report = (r.bytes as f64, span_us(r.from_us, r.to_us));
        let skip = r.units.len().saturating_sub(self.units.len());
        for u in r.units.iter().skip(skip) {
            let taken_span = self
                .spans
                .iter()
                .rev()
                .find(|s| s.0 == u.unit)
                .map_or(0.0, |s| secs(s.2 - s.1));
            let [latest, _] = self.units;
            self.units = [
                UnitFields {
                    frames: u.frames.len() as f64,
                    bytes: f64::from(u.bytes),
                    read_span: span_us(u.first_us, u.last_us),
                    taken_span,
                },
                latest,
            ];
        }
    }
}

/// Turns a node's observations into the tokens of a reading (see the
/// [module docs](self)). Its links are fixed when it is built.
#[derive(Clone, Debug)]
pub struct Tokenizer {
    links: Vec<LinkState>,
    rows: Ring<N_COLS>,
    /// The unsent bytes now over every link: their sum, their most and the
    /// links with any.
    unsent: [u64; 3],
    numeric: Vec<f64>,
    categorical: Vec<u32>,
    /// Present links by bytes taken over the last 2 s.
    order: Vec<(u64, usize)>,
}

impl Tokenizer {
    /// A tokenizer for `present.len()` links, each present or not as
    /// `present` says until an [`Obs::Present`] says otherwise.
    pub fn new(present: &[bool]) -> Self {
        Tokenizer {
            links: present.iter().map(|&p| LinkState::new(p)).collect(),
            rows: Ring::new(NODE_STEPS + 1),
            unsent: [0; 3],
            numeric: Vec::with_capacity(MAX_TOKENS * NUMERIC_FIELDS),
            categorical: Vec::with_capacity(MAX_TOKENS * CATEGORICAL_FIELDS),
            order: Vec::with_capacity(present.len()),
        }
    }

    fn node_init(&self) -> [u64; N_COLS] {
        let mut row = [0; N_COLS];
        for (col, v) in [N_UNSENT_SUM, N_UNSENT_MAX, N_UNSENT_LINKS]
            .into_iter()
            .zip(self.unsent)
        {
            if let Some(c) = row.get_mut(col) {
                *c = v;
            }
        }
        row
    }

    fn add(&mut self, col: usize, v: u64) {
        if let Some(c) = self.rows.head_mut().and_then(|r| r.get_mut(col)) {
            *c = c.saturating_add(v);
        }
    }

    /// Recomputes the node's current unsent aggregates over every link and
    /// writes them into the newest step's row.
    fn recompute_unsent(&mut self) {
        let (mut sum, mut most, mut with) = (0u64, 0u64, 0u64);
        for l in &self.links {
            sum = sum.saturating_add(l.unsent);
            most = most.max(l.unsent);
            with += u64::from(l.unsent > 0);
        }
        self.unsent = [sum, most, with];
        let init = self.node_init();
        if let Some(row) = self.rows.head_mut() {
            for c in [N_UNSENT_SUM, N_UNSENT_MAX, N_UNSENT_LINKS] {
                if let (Some(v), Some(&x)) = (row.get_mut(c), init.get(c)) {
                    *v = x;
                }
            }
        }
    }

    /// Takes one observation at `now`. An observation of a link it wasn't
    /// built with is ignored.
    pub fn observe(&mut self, now: Time, obs: &Obs<'_>) {
        let init = self.node_init();
        let step = self.rows.advance(step_of(now), init);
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
        let Some(l) = self.links.get_mut(link) else {
            return;
        };
        l.advance(step);
        match *obs {
            Obs::Queued { bytes, .. } => self.add(N_QUEUED, bytes),
            Obs::Taken {
                bytes, class, unit, ..
            } => {
                l.path.wrote(bytes, class != Class::Probe);
                let col = class_col(class);
                if let Some(row) = l.rows.head_mut() {
                    for c in [
                        Some(L_COL_ALL),
                        col.and_then(|c| L_COL_TAKEN.get(c).copied()),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if let Some(v) = row.get_mut(c) {
                            *v = v.saturating_add(bytes);
                        }
                    }
                }
                if let (Some(u), Class::Push | Class::Answer) = (unit, class) {
                    l.took(u, now);
                }
                if let Some(c) = col.and_then(|c| N_TAKEN.get(c).copied()) {
                    self.add(c, bytes);
                }
            }
            Obs::Dropped { bytes, .. } => self.add(N_DROPPED, bytes),
            Obs::Wrote { bytes, .. } => self.add(N_WROTE, bytes),
            Obs::Probe { nonce, .. } => {
                l.path.probe(nonce, now);
                self.add(N_PROBES, 1);
            }
            Obs::Echo { nonce, .. } => {
                let _ = l.path.echo(nonce, now);
                self.add(N_ECHOES, 1);
            }
            Obs::Report { report, .. } => l.report(report),
            Obs::Unsent { bytes, .. } => {
                l.unsent = bytes;
                if let Some(v) = l.rows.head_mut().and_then(|r| r.get_mut(L_COL_UNSENT)) {
                    *v = (*v).max(bytes);
                }
                self.recompute_unsent();
            }
            Obs::Present { present, .. } => {
                if l.set_present(present) {
                    self.recompute_unsent();
                }
            }
        }
    }

    /// The tokens of a reading at `now` under `ctx`, in buffers the
    /// tokenizer reuses: the query, the links, then the bins.
    pub fn tokens(&mut self, now: Time, ctx: &Ctx) -> Tokens<'_> {
        let init = self.node_init();
        let head = self.rows.advance(step_of(now), init);
        for l in &mut self.links {
            l.advance(head);
        }
        // Every window ends with the step before the one that holds now.
        let c = head - 1;
        self.numeric.clear();
        self.categorical.clear();

        let mut raw = [0.0; RAW_FIELDS];
        set(&mut raw, F::QCopies, ctx.copies as f64);
        set(&mut raw, F::QCopyRate, ctx.copy_rate);
        set(&mut raw, F::QElapsed, secs(ctx.elapsed));
        let present = self.links.iter().filter(|l| l.present).count();
        set(&mut raw, F::QLinks, present as f64);
        for (span, (taken, wrote)) in SPANS.iter().zip(Q_TAKEN.iter().zip(Q_WROTE)) {
            let from = c - span + 1;
            let mut all = 0u64;
            for (&col, &f) in N_TAKEN.iter().zip(taken) {
                let v = self.rows.sum(col, from, c);
                all = all.saturating_add(v);
                set(&mut raw, f, v as f64);
            }
            if let Some(&f) = taken.get(3) {
                set(&mut raw, f, all as f64);
            }
            set(&mut raw, wrote, self.rows.sum(N_WROTE, from, c) as f64);
        }
        let [unsent, _, _] = self.unsent;
        set(&mut raw, F::QUnsent, unsent as f64);
        let cut = u32::from(ctx.cut);
        let role = match ctx.role {
            Role::Seed => 0,
            Role::Relay => 1,
        };
        push(
            &mut self.numeric,
            &mut self.categorical,
            &raw,
            [KIND_QUERY, role, cut],
        );

        self.order.clear();
        for (i, l) in self.links.iter().enumerate() {
            if l.present {
                let bytes = l.rows.sum(L_COL_ALL, c - LINK_STEPS + 1, c);
                self.order.push((bytes, i));
            }
        }
        self.order
            .sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for &(_, i) in self.order.iter().take(LINK_TOKENS) {
            let Some(l) = self.links.get(i) else {
                continue;
            };
            raw = [0.0; RAW_FIELDS];
            if let Some(r) = l.path.reading(now) {
                set(&mut raw, F::LRtt, secs(r.rtt));
                set(&mut raw, F::LBase, r.base.map_or(0.0, secs));
                set(&mut raw, F::LRecentMin, r.recent_min.map_or(0.0, secs));
                set(&mut raw, F::LRate, r.rate.unwrap_or(0) as f64);
                set(&mut raw, F::LQueued, r.queued.unwrap_or(0) as f64);
                set(&mut raw, F::LEchoAge, secs(r.age(now)));
            }
            set(&mut raw, F::LUnsent, l.unsent as f64);
            let most = l
                .rows
                .max(L_COL_UNSENT, c - UNSENT_STEPS + 1, c)
                .max(l.unsent);
            set(&mut raw, F::LUnsentMax1s, most as f64);
            for (span, fields) in LINK_SPANS.iter().zip(L_TAKEN) {
                for (&col, f) in L_COL_TAKEN.iter().zip(fields) {
                    set(&mut raw, f, l.rows.sum(col, c - span + 1, c) as f64);
                }
            }
            set(&mut raw, F::LReportBytes, l.report.0);
            set(&mut raw, F::LReportSpan, l.report.1);
            for (u, [frames, bytes, read, taken]) in l.units.iter().zip(L_UNITS) {
                set(&mut raw, frames, u.frames);
                set(&mut raw, bytes, u.bytes);
                set(&mut raw, read, u.read_span);
                set(&mut raw, taken, u.taken_span);
            }
            push(
                &mut self.numeric,
                &mut self.categorical,
                &raw,
                [KIND_LINK, 0, 0],
            );
        }

        for k in 0..BINS as i64 {
            let to = c - k * BIN_STEPS;
            let from = to - BIN_STEPS + 1;
            raw = [0.0; RAW_FIELDS];
            let start = Time::from_unix_nanos(from.saturating_mul(STEP_NS));
            set(&mut raw, F::BStart, secs(start - now));
            let sum = |col| self.rows.sum(col, from, to) as f64;
            set(&mut raw, F::BQueued, sum(N_QUEUED));
            for (&col, f) in N_TAKEN
                .iter()
                .zip([F::BTakenPush, F::BTakenAnswer, F::BTakenControl])
            {
                set(&mut raw, f, sum(col));
            }
            set(&mut raw, F::BWrote, sum(N_WROTE));
            set(&mut raw, F::BDropped, sum(N_DROPPED));
            set(&mut raw, F::BProbes, sum(N_PROBES));
            set(&mut raw, F::BEchoes, sum(N_ECHOES));
            let end = |col| {
                self.rows
                    .get(to)
                    .and_then(|r| r.get(col))
                    .map_or(0.0, |&v| v as f64)
            };
            set(&mut raw, F::BUnsentSum, end(N_UNSENT_SUM));
            set(&mut raw, F::BUnsentMax, end(N_UNSENT_MAX));
            set(&mut raw, F::BUnsentLinks, end(N_UNSENT_LINKS));
            push(
                &mut self.numeric,
                &mut self.categorical,
                &raw,
                [KIND_BIN, 0, 0],
            );
        }

        Tokens {
            n: self.categorical.len() / CATEGORICAL_FIELDS,
            numeric: &self.numeric,
            categorical: &self.categorical,
        }
    }
}

/// A token's raw field `f` among its numeric fields (0 past their end).
pub(crate) fn raw_field(numeric: &[f64], f: F) -> f64 {
    numeric.get(2 * f as usize).copied().unwrap_or(0.0)
}

fn set(raw: &mut [f64; RAW_FIELDS], f: F, v: f64) {
    if let Some(x) = raw.get_mut(f as usize) {
        *x = v;
    }
}

/// Appends a token: each raw field and its lg, then its categorical values.
fn push(
    numeric: &mut Vec<f64>,
    categorical: &mut Vec<u32>,
    raw: &[f64; RAW_FIELDS],
    cats: [u32; CATEGORICAL_FIELDS],
) {
    for &v in raw {
        numeric.push(v);
        numeric.push(lg(v));
    }
    categorical.extend_from_slice(&cats);
}

/// When a reading runs the net: the first does, then the first at or past
/// each [`PERIOD`] from it, so readings every 100 ms run it at every
/// second reading (0, 200, 400 ms and so on), five times a second. After a
/// gap of a period or more the next period starts at the reading.
#[derive(Clone, Copy, Debug, Default)]
pub struct Schedule {
    next: Option<Time>,
}

impl Schedule {
    /// Whether a reading at `now` runs the net; if it does, the schedule
    /// moves on.
    pub fn due(&mut self, now: Time) -> bool {
        match self.next {
            Some(next) if now < next => false,
            Some(next) if now - next < PERIOD => {
                self.next = Some(next + PERIOD);
                true
            }
            _ => {
                self.next = Some(now + PERIOD);
                true
            }
        }
    }
}

/// Why a net can't be a [`LoopedMeter`].
#[derive(Debug, thiserror::Error)]
pub enum LoopedMeterError {
    #[error(transparent)]
    Weights(#[from] strims_looped::Error),
    #[error("the net reads {found} numeric fields, the schema has {expected}")]
    NumericFields { expected: usize, found: usize },
    #[error("the net reads {found} categorical fields, the schema has {expected}")]
    CategoricalFields { expected: usize, found: usize },
    #[error("categorical field {field}'s table has {found} values, the schema {expected}")]
    Values {
        field: &'static str,
        expected: usize,
        found: usize,
    },
    #[error("the net costs {flops} FLOPs over {tokens} tokens, past the cap of {cap}")]
    Flops { flops: u64, tokens: usize, cap: u64 },
    #[error(
        "the net's meta.schema is {}, the meter reads \"{}\"",
        quoted(.found.as_deref()),
        SCHEMA_ID
    )]
    Schema { found: Option<String> },
}

fn quoted(s: Option<&str>) -> String {
    s.map_or_else(|| "missing".to_owned(), |s| format!("\"{s}\""))
}

/// Checks that `net` was written for this schema (its `meta.schema` is
/// [`SCHEMA_ID`]), reads its tokens and costs at most
/// [`MAX_FLOPS_PER_READING`] over [`MAX_TOKENS`] of them (its cost only
/// grows with the tokens).
pub fn check(net: &Net) -> Result<(), LoopedMeterError> {
    if net.meta("schema") != Some(SCHEMA_ID) {
        return Err(LoopedMeterError::Schema {
            found: net.meta("schema").map(str::to_owned),
        });
    }
    if net.numeric_fields() != NUMERIC_FIELDS {
        return Err(LoopedMeterError::NumericFields {
            expected: NUMERIC_FIELDS,
            found: net.numeric_fields(),
        });
    }
    if net.categorical_fields() != CATEGORICAL_FIELDS {
        return Err(LoopedMeterError::CategoricalFields {
            expected: CATEGORICAL_FIELDS,
            found: net.categorical_fields(),
        });
    }
    for (&(field, values), table) in CATEGORICAL.iter().zip(&net.embedding().tables) {
        if table.rows != values.len() {
            return Err(LoopedMeterError::Values {
                field,
                expected: values.len(),
                found: table.rows,
            });
        }
    }
    let flops = net.flops(MAX_TOKENS);
    if flops > MAX_FLOPS_PER_READING {
        return Err(LoopedMeterError::Flops {
            flops,
            tokens: MAX_TOKENS,
            cap: MAX_FLOPS_PER_READING,
        });
    }
    Ok(())
}

/// The looped transformer meter: a [`Tokenizer`] over the node's links and
/// a net of hand-written weights over its tokens. The net runs at the
/// first reading and then at the first reading at or past each
/// [`PERIOD`] from the last run ([`Schedule`]): at every second reading of
/// a node that reads every 100 ms. A reading between runs is the last
/// run's. Its reading is 2^out\[0\] bytes per second by
/// [`strims_looped::exp2`], none where that isn't finite (out\[0\] NaN,
/// or 1024 and up): an out\[0\] at or below −1075, −∞ too, reads 0. The
/// net's other outputs are its diagnostics ([`LoopedMeter::outputs`]).
#[derive(Debug)]
pub struct LoopedMeter {
    net: Net,
    runner: Runner,
    tokenizer: Tokenizer,
    schedule: Schedule,
    out: Vec<f64>,
    capacity: Option<f64>,
}

impl LoopedMeter {
    /// A meter of the net in the weights file `json` ([`Net::from_json`])
    /// for `present.len()` links ([`Tokenizer::new`]); the net must pass
    /// [`check`], so the file's `meta.schema` must be [`SCHEMA_ID`].
    pub fn new(json: &str, present: &[bool]) -> Result<Self, LoopedMeterError> {
        Self::with_net(Net::from_json(json)?, present)
    }

    /// A meter of `net`, which must pass [`check`]. A run over
    /// [`MAX_TOKENS`] tokens of zeros sizes its buffers, so no reading
    /// allocates.
    pub fn with_net(net: Net, present: &[bool]) -> Result<Self, LoopedMeterError> {
        check(&net)?;
        let mut runner = Runner::new();
        let numeric = vec![0.0; MAX_TOKENS * NUMERIC_FIELDS];
        let categorical = vec![0; MAX_TOKENS * CATEGORICAL_FIELDS];
        let out_len = runner
            .run(
                &net,
                Tokens {
                    n: MAX_TOKENS,
                    numeric: &numeric,
                    categorical: &categorical,
                },
            )?
            .out
            .len();
        Ok(LoopedMeter {
            net,
            runner,
            tokenizer: Tokenizer::new(present),
            schedule: Schedule::default(),
            out: Vec::with_capacity(out_len),
            capacity: None,
        })
    }

    pub fn net(&self) -> &Net {
        &self.net
    }

    pub fn observe(&mut self, now: Time, obs: &Obs<'_>) {
        self.tokenizer.observe(now, obs);
    }

    /// The uplink, bytes per second: run at `now` if the schedule says so,
    /// else as last run.
    pub fn reading(&mut self, now: Time, ctx: &Ctx) -> Option<f64> {
        if self.schedule.due(now) {
            let tokens = self.tokenizer.tokens(now, ctx);
            self.out.clear();
            self.capacity = None;
            if let Ok(run) = self.runner.run(&self.net, tokens) {
                self.out.extend_from_slice(run.out);
                self.capacity = run.out.first().map(|&o| exp2(o)).filter(|c| c.is_finite());
            }
        }
        self.capacity
    }

    /// The net's whole readout as last run (empty before the first
    /// reading): out\[0\] the uplink's log₂, the rest its diagnostics.
    pub fn outputs(&self) -> &[f64] {
        &self.out
    }
}
