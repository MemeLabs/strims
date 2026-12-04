// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! With [`Scenario::decisions`](crate::Scenario::decisions)
//! (`STRIMS_SIM_DECISIONS=1`, with the tables), every node's swarm-controller
//! decisions, a row each in the `decisions` table, with the inputs each
//! compared as the node had them, so that a decision can be judged later
//! against what the run's other tables say became of it.
//!
//! The decisions are the ppspp runner's tap events (`strims_ppspp::TapKind`)
//! of the kinds [`kind_name`] names, as each node's decision log
//! (`NodeConfig::decision_log`) hands them over at the end of the pass
//! that made them: its answers to children's requests and its sheds, its
//! parents' sheds and declines, its parent checks, prunes, switches and
//! open timeouts, an adaptive seed's holders, budget, first wave and
//! window, the push hits, late pushes and misses its parent choices led
//! to, and its request rounds. The tap's other events (peers, swarms and
//! channels coming and going, data sent, refused, dropped or stale,
//! request timeouts, upload and answer-rate readings) are left out.
//!
//! The parent checks (`parent_checks`, [`Scenario::parent_checks`]) and the
//! loop analysis ([`crate::loops`]) read the same log, so the three take
//! one tap; a ppspp capture takes it too, and doesn't mix with them.
//!
//! `row` maps a record to its row, whose columns are
//! `crates/strims-wan/fields.toml`'s (`[columns.decisions.*]`). The run
//! writes the rows as it takes the records ([`Writer`]), at each stats
//! sample and once the nodes are gone, rather than holding them to its end:
//! a row's record is a few hundred bytes, and the push rows come at the
//! stream's chunk rate at every node.
//!
//! [`Scenario::parent_checks`]: crate::Scenario::parent_checks

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use strims_base::time::Time;
use strims_ppspp::{Admission, AdmitRule, LagEstimate, Shed, TapKind};

use crate::fields::cols::Decisions as C;
use crate::spec::HostIx;
use crate::tables::{Table, ms_since};

/// A decision of `node`'s swarm controller: a tap event of a kind
/// [`kind_name`] names, as the node's decision log gave it, its hosts named
/// by index (`None` for none, or one the node couldn't name).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecisionRecord {
    /// When, in run time: the end of the node's pass that decided.
    pub at: Duration,
    pub node: HostIx,
    /// The scenario swarm, by index; `None` for one the scenario doesn't
    /// name.
    pub swarm: Option<usize>,
    /// The swarm's stream count, which gives a chunk its stream: its
    /// sequence number's low bits, as the schedulers take them (the count
    /// less one, masked).
    pub streams: usize,
    /// The peer the event is about.
    pub peer: Option<HostIx>,
    /// A parent check's runner-up.
    pub runner_up: Option<HostIx>,
    /// A parent check's open parent, or a switch's replaced parent.
    pub parent: Option<HostIx>,
    /// The node's clock at run time zero: the times `kind` holds, less it,
    /// are run time.
    pub epoch: Time,
    pub kind: TapKind,
}

/// Every decision kind's name, in [`kind_name`]'s order.
pub const KINDS: [&str; 20] = [
    "admitted",
    "rejected",
    "shed",
    "shed_by",
    "declined",
    "parent_choice",
    "pruned",
    "switched",
    "open_timeout",
    "holder_joined",
    "holder_left",
    "holder_silent",
    "holder_unserved",
    "seed_budget",
    "seed_first_wave",
    "seed_window",
    "push_hit",
    "push_late",
    "push_miss",
    "request_round",
];

/// The table's name for a tap event of `kind`, if it is a decision: one
/// of [`KINDS`]; `None` for the tap's other events.
pub fn kind_name(kind: &TapKind) -> Option<&'static str> {
    Some(match kind {
        TapKind::Admitted { .. } => "admitted",
        TapKind::Rejected { .. } => "rejected",
        TapKind::Shed { .. } => "shed",
        TapKind::ShedBy { .. } => "shed_by",
        TapKind::Declined { .. } => "declined",
        TapKind::ParentChoice { .. } => "parent_choice",
        TapKind::Pruned { .. } => "pruned",
        TapKind::Switched { .. } => "switched",
        TapKind::OpenTimeout { .. } => "open_timeout",
        TapKind::HolderJoined { .. } => "holder_joined",
        TapKind::HolderLeft { .. } => "holder_left",
        TapKind::HolderSilent => "holder_silent",
        TapKind::HolderUnserved { .. } => "holder_unserved",
        TapKind::SeedBudget { .. } => "seed_budget",
        TapKind::SeedFirstWave { .. } => "seed_first_wave",
        TapKind::SeedWindow { .. } => "seed_window",
        TapKind::PushHit { .. } => "push_hit",
        TapKind::PushLate { .. } => "push_late",
        TapKind::PushMiss { .. } => "push_miss",
        TapKind::RequestRound(_) => "request_round",
        TapKind::PeerAdded
        | TapKind::PeerRemoved
        | TapKind::SwarmAdded
        | TapKind::SwarmRemoved
        | TapKind::ChannelOpened { .. }
        | TapKind::ChannelClosed
        | TapKind::DataSent { .. }
        | TapKind::DataRefused { .. }
        | TapKind::DataDropped { .. }
        | TapKind::PushStale { .. }
        | TapKind::PushSuppressed { .. }
        | TapKind::PushCancelled { .. }
        | TapKind::DataStale { .. }
        | TapKind::PushUnsolicited { .. }
        | TapKind::RequestTimeout { .. }
        | TapKind::Upload(_)
        | TapKind::AnswerRate { .. }
        | TapKind::Lost { .. } => return None,
    })
}

/// The table's columns, in the order fields.toml declares them, so that a
/// column's index in [`Row`] is its discriminant.
pub(crate) const COLUMNS: [C; 69] = [
    C::TMs,
    C::Node,
    C::N,
    C::Swarm,
    C::Peer,
    C::Stream,
    C::Kind,
    C::Seq,
    C::Why,
    C::Extra,
    C::UploadBps,
    C::CommittedBps,
    C::OthersBps,
    C::StreamBps,
    C::CapacityBps,
    C::TargetPermille,
    C::StreamChildren,
    C::Holders,
    C::Copies,
    C::Held,
    C::PerHolder,
    C::BusyPermille,
    C::ExcessBps,
    C::Closed,
    C::StreamsKept,
    C::Action,
    C::BestLagUs,
    C::RunnerUpPeer,
    C::RunnerUpLagUs,
    C::Parent,
    C::ParentHaveUs,
    C::ParentPushUs,
    C::Unready,
    C::Subscriber,
    C::BackedOff,
    C::Stale,
    C::Behind,
    C::Votes,
    C::SilentMisses,
    C::SinceHitUs,
    C::MissRatePpm,
    C::Expected,
    C::Pushes,
    C::AgeUs,
    C::LagMeanUs,
    C::LagDevUs,
    C::LagPeakUs,
    C::LagDeadlineUs,
    C::WaitedUs,
    C::Satellite,
    C::RttUs,
    C::Reporters,
    C::Budget,
    C::BudgetCapacityBps,
    C::EarlyBps,
    C::Neighbours,
    C::Pushed,
    C::PushedBehind,
    C::LagUs,
    C::DeadlineMs,
    C::FirstSeenMs,
    C::Counted,
    C::FloorSeq,
    C::WindowBytes,
    C::InFlightBytes,
    C::Room,
    C::Fit,
    C::Candidates,
    C::Requested,
];

/// A field of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cell {
    Int(i64),
    Text(&'static str),
    Bool(bool),
}

impl std::fmt::Display for Cell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Cell::Int(x) => write!(f, "{x}"),
            Cell::Text(s) => f.write_str(s),
            Cell::Bool(b) => write!(f, "{b}"),
        }
    }
}

/// A row of the table: its fields in [`COLUMNS`]' order, `None` empty.
pub(crate) type Row = [Option<Cell>; COLUMNS.len()];

/// A row being filled.
struct Fill(Row);

impl Fill {
    fn set(&mut self, c: C, v: Cell) {
        if let Some(x) = self.0.get_mut(c as usize) {
            *x = Some(v);
        }
    }

    fn int(&mut self, c: C, v: u64) {
        self.set(c, Cell::Int(i64::try_from(v).unwrap_or(i64::MAX)));
    }

    fn opt(&mut self, c: C, v: Option<u64>) {
        if let Some(v) = v {
            self.int(c, v);
        }
    }

    fn host(&mut self, c: C, h: Option<HostIx>) {
        self.opt(c, h.map(|h| h as u64));
    }

    fn us(&mut self, c: C, d: strims_base::time::Duration) {
        self.set(c, Cell::Int(d.as_micros()));
    }

    fn opt_us(&mut self, c: C, d: Option<strims_base::time::Duration>) {
        if let Some(d) = d {
            self.us(c, d);
        }
    }

    fn text(&mut self, c: C, s: &'static str) {
        self.set(c, Cell::Text(s));
    }

    fn flag(&mut self, c: C, b: bool) {
        self.set(c, Cell::Bool(b));
    }

    /// A chunk bin's first chunk.
    fn seq(&mut self, c: C, bin: strims_binmap::Bin) {
        self.int(c, bin.base_left().0 >> 1);
    }

    fn lag(&mut self, l: &LagEstimate) {
        self.us(C::LagMeanUs, l.mean);
        self.us(C::LagDevUs, l.dev);
        self.us(C::LagPeakUs, l.peak);
        self.us(C::LagDeadlineUs, l.deadline);
    }

    fn admission(&mut self, a: &Admission) {
        self.text(C::Why, strims_ppspp::admit_rule_name(a.rule));
        self.flag(C::Extra, a.extra);
        self.int(C::UploadBps, a.upload_rate);
        self.int(C::CommittedBps, a.committed);
        self.int(C::OthersBps, a.others);
        self.int(C::StreamBps, a.stream_rate);
        self.opt(C::CapacityBps, a.capacity);
        self.int(C::TargetPermille, a.target_permille);
        self.int(C::StreamChildren, a.stream_children);
        // An adaptive seed's grant read these where its rule decided; the
        // tap's zeros elsewhere are no readings.
        let seed = matches!(
            a.rule,
            AdmitRule::SeedHolder
                | AdmitRule::SeedBarred
                | AdmitRule::SeedNoCopy
                | AdmitRule::SeedStreamsHeld
        );
        if seed {
            self.int(C::Holders, a.holders);
            self.int(C::Copies, a.copies);
            self.int(C::Held, a.held);
            self.opt(C::PerHolder, per_holder(a.per_holder));
        }
    }
}

/// A holder's share of streams, `None` while the budget is unmeasured (the
/// seed's `usize::MAX`).
fn per_holder(n: u64) -> Option<u64> {
    (n != usize::MAX as u64).then_some(n)
}

/// The `decisions` table as a run writes it: each record's row
/// ([`row`]) as the run takes it, numbered in its node's order.
pub(crate) struct Writer {
    table: Table,
    dir: PathBuf,
    /// The first swarm's stream start, in run time: the rows' times are ms
    /// from it.
    start: Duration,
    /// Each host's rows so far: its next row's `n`.
    made: Vec<u64>,
}

impl std::fmt::Debug for Writer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Writer")
            .field("dir", &self.dir)
            .field("rows", &self.made.iter().sum::<u64>())
            .finish_non_exhaustive()
    }
}

impl Writer {
    /// Creates the table in `dir` for `hosts` hosts, its times from
    /// `start`.
    pub(crate) fn new(dir: &Path, start: Duration, hosts: usize) -> io::Result<Writer> {
        std::fs::create_dir_all(dir)?;
        Ok(Writer {
            table: Table::new(dir, &COLUMNS)?,
            dir: dir.to_owned(),
            start,
            made: vec![0; hosts],
        })
    }

    /// Writes `r`'s row, the next of its node's.
    pub(crate) fn write(&mut self, r: &DecisionRecord) {
        if r.node >= self.made.len() {
            self.made.resize(r.node + 1, 0);
        }
        let Some(n) = self.made.get_mut(r.node) else {
            return;
        };
        self.table.opt_fields(&row(r, *n, self.start));
        *n += 1;
    }

    /// Writes the rows not written yet and the table's schema: the first
    /// write that failed, if one did, naming the table's directory.
    pub(crate) fn finish(self) -> Result<(), String> {
        let dir = self.dir;
        self.table
            .finish()
            .map_err(|e| format!("decisions in {}: {e}", dir.display()))
    }
}

/// Record `r`'s row, the `n`th of its node's, its times in ms from
/// `start` (the first swarm's stream start, in run time).
pub(crate) fn row(r: &DecisionRecord, n: u64, start: Duration) -> Row {
    let mut f = Fill([None; COLUMNS.len()]);
    let ms = |t: Time| (t - r.epoch).to_std().map(|at| ms_since(at, start));
    f.set(C::TMs, Cell::Int(ms_since(r.at, start)));
    f.host(C::Node, Some(r.node));
    f.int(C::N, n);
    f.host(C::Swarm, r.swarm);
    f.host(C::Peer, r.peer);
    if let Some(k) = kind_name(&r.kind) {
        f.text(C::Kind, k);
    }
    // A push row's chunk, and its stream.
    let chunk = |f: &mut Fill, bin: strims_binmap::Bin| {
        f.seq(C::Seq, bin);
        if r.swarm.is_some() {
            let seq = bin.base_left().0 >> 1;
            f.int(C::Stream, seq & (r.streams.max(1) as u64 - 1));
        }
    };
    let stream = |f: &mut Fill, s: u16| f.int(C::Stream, u64::from(s));
    match r.kind {
        TapKind::Admitted { stream: s, why } | TapKind::Rejected { stream: s, why } => {
            stream(&mut f, s);
            f.admission(&why);
        }
        TapKind::Shed { stream: s, why } => {
            stream(&mut f, s);
            match why {
                Shed::Saturated {
                    busy,
                    committed,
                    others,
                    capacity,
                    excess,
                    count,
                } => {
                    f.text(C::Why, "saturated");
                    f.int(C::BusyPermille, busy);
                    f.int(C::CommittedBps, committed);
                    f.int(C::OthersBps, others);
                    f.int(C::CapacityBps, capacity);
                    f.int(C::ExcessBps, excess);
                    f.int(C::Closed, count);
                }
                Shed::SeedBudget { room } => {
                    f.text(C::Why, "seed_budget");
                    f.int(C::StreamsKept, room);
                }
                Shed::Silent => f.text(C::Why, "silent"),
                Shed::HolderLeft => f.text(C::Why, "holder_left"),
            }
        }
        TapKind::ShedBy { stream: s } | TapKind::Declined { stream: s } => stream(&mut f, s),
        TapKind::ParentChoice { stream: s, choice } => {
            stream(&mut f, s);
            f.text(C::Action, choice.action.name());
            f.opt_us(C::BestLagUs, choice.best.map(|b| b.1));
            f.host(C::RunnerUpPeer, r.runner_up);
            f.opt_us(C::RunnerUpLagUs, choice.runner_up.map(|u| u.1));
            f.host(C::Parent, r.parent);
            f.opt_us(C::ParentHaveUs, choice.parent_have);
            f.opt_us(C::ParentPushUs, choice.parent_push);
            f.int(C::Unready, choice.unready);
            f.int(C::Subscriber, choice.subscriber);
            f.int(C::BackedOff, choice.backed_off);
            f.int(C::Stale, choice.stale);
            f.int(C::Behind, choice.behind);
            f.int(C::Votes, choice.votes);
        }
        TapKind::Pruned { stream: s, why } => {
            stream(&mut f, s);
            let rule = match (why.silent, why.lossy) {
                (true, true) => "both",
                (true, false) => "silent",
                _ => "lossy",
            };
            f.text(C::Why, rule);
            f.int(C::SilentMisses, why.silent_misses);
            f.opt_us(C::SinceHitUs, why.since_hit);
            f.int(C::MissRatePpm, why.miss_rate_ppm);
            f.int(C::Expected, why.expected);
            f.int(C::Pushes, why.pushes);
            f.opt_us(C::AgeUs, why.age);
            f.lag(&why.lag);
        }
        TapKind::Switched { stream: s, .. } => {
            stream(&mut f, s);
            f.host(C::Parent, r.parent);
        }
        TapKind::OpenTimeout { stream: s, waited } => {
            stream(&mut f, s);
            f.us(C::WaitedUs, waited);
        }
        TapKind::HolderJoined { satellite } => f.flag(C::Satellite, satellite),
        TapKind::HolderSilent => {}
        TapKind::HolderLeft { why, copies, rtt } => {
            f.text(C::Why, strims_ppspp::holder_left_name(why));
            f.int(C::Copies, copies);
            f.opt_us(C::RttUs, rtt);
        }
        TapKind::HolderUnserved { reporters } => f.int(C::Reporters, reporters),
        TapKind::SeedBudget {
            cause,
            budget,
            copies,
            streams,
            capacity,
            budget_capacity,
            stream_rate,
            early_rate,
            others,
        } => {
            f.text(C::Why, cause.name());
            f.int(C::Budget, budget);
            f.int(C::Copies, copies);
            f.opt(C::PerHolder, per_holder(streams));
            f.opt(C::CapacityBps, capacity);
            f.opt(C::BudgetCapacityBps, budget_capacity);
            f.opt(C::StreamBps, stream_rate);
            f.opt(C::EarlyBps, early_rate);
            f.int(C::OthersBps, others);
        }
        TapKind::SeedFirstWave {
            capacity,
            early_rate,
            others,
            neighbours,
            copies,
        } => {
            f.int(C::CapacityBps, capacity);
            f.int(C::EarlyBps, early_rate);
            f.int(C::OthersBps, others);
            f.int(C::Neighbours, neighbours);
            f.int(C::Copies, copies);
        }
        TapKind::SeedWindow {
            copies,
            pushed,
            behind,
        } => {
            f.int(C::Copies, copies);
            f.int(C::Pushed, pushed);
            f.int(C::PushedBehind, behind);
        }
        TapKind::PushHit { bin, lag } | TapKind::PushLate { bin, lag } => {
            chunk(&mut f, bin);
            f.us(C::LagUs, lag);
        }
        TapKind::PushMiss {
            bin,
            deadline,
            first_seen,
            counted,
            lag,
        } => {
            chunk(&mut f, bin);
            if let Some(t) = ms(deadline) {
                f.set(C::DeadlineMs, Cell::Int(t));
            }
            if first_seen != Time::EPOCH
                && let Some(t) = ms(first_seen)
            {
                f.set(C::FirstSeenMs, Cell::Int(t));
            }
            f.flag(C::Counted, counted);
            f.lag(&lag);
        }
        TapKind::RequestRound(q) => {
            f.seq(C::FloorSeq, q.floor);
            f.int(C::WindowBytes, q.cap);
            f.int(C::InFlightBytes, q.in_flight);
            f.int(C::Room, q.room);
            f.int(C::Fit, q.fit);
            f.int(C::Candidates, q.candidates);
            f.int(C::Requested, q.requested);
        }
        _ => {}
    }
    f.0
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use strims_base::time::Duration as D;
    use strims_binmap::Bin;
    use strims_ppspp::{
        BudgetCause, HolderLeft, ParentAction, ParentChoice, PeerKey, Prune, RequestRound,
    };

    /// The node's clock reads this at run time zero.
    const EPOCH: Time = Time::from_unix_millis(1_700_000_000_000);
    /// The stream starts 2 s into the run.
    const START: Duration = Duration::from_secs(2);

    fn record(kind: TapKind) -> DecisionRecord {
        DecisionRecord {
            at: Duration::from_millis(3_250),
            node: 4,
            swarm: Some(1),
            streams: 8,
            peer: Some(7),
            runner_up: None,
            parent: None,
            epoch: EPOCH,
            kind,
        }
    }

    /// Row `r`'s fields by column name, the empty ones left out.
    fn fields(r: &Row) -> Vec<(&'static str, String)> {
        COLUMNS
            .iter()
            .zip(r)
            .filter_map(|(c, v)| Some((c.name(), (*v)?.to_string())))
            .collect()
    }

    /// The row of `r`: its common columns checked, then the kind's own,
    /// by name, its stream among them.
    fn kind_fields(r: &DecisionRecord) -> Vec<(&'static str, String)> {
        let mut all = fields(&row(r, 5, START));
        let common: Vec<(&str, String)> = all.drain(..5).collect();
        let want = [
            ("t_ms", "1250"),
            ("node", "4"),
            ("n", "5"),
            ("swarm", "1"),
            ("peer", "7"),
        ];
        assert_eq!(common, own(&want), "{r:?}");
        let kind = all.iter().position(|(c, _)| *c == "kind").unwrap();
        assert_eq!(all.remove(kind).1, kind_name(&r.kind).unwrap());
        all
    }

    fn own(pairs: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
        pairs.iter().map(|&(c, v)| (c, v.to_owned())).collect()
    }

    #[test]
    fn the_columns_are_the_generated_ones_in_order() {
        for (i, c) in COLUMNS.iter().enumerate() {
            assert_eq!(*c as usize, i, "{}", c.name());
        }
        // Every column the table declares.
        let names: std::collections::BTreeSet<&str> = COLUMNS.iter().map(|c| c.name()).collect();
        assert_eq!(names.len(), COLUMNS.len());
    }

    #[test]
    fn every_decision_kind_has_its_name_and_the_rest_none() {
        let kinds = sample_kinds();
        let names: Vec<&str> = kinds.iter().filter_map(kind_name).collect();
        assert_eq!(names, KINDS);
        for k in [
            TapKind::PeerAdded,
            TapKind::DataSent {
                bin: Bin(0),
                push: true,
                queued: Time::EPOCH,
            },
            TapKind::RequestTimeout {
                bin: Bin(0),
                requested: Time::EPOCH,
                timeout: D::ZERO,
            },
            TapKind::Upload(Default::default()),
            TapKind::AnswerRate {
                rate: 1,
                reading: None,
            },
            TapKind::Lost { count: 1 },
        ] {
            assert_eq!(kind_name(&k), None, "{k:?}");
        }
    }

    /// One event of each decision kind, in [`KINDS`]' order.
    fn sample_kinds() -> Vec<TapKind> {
        let admission = Admission {
            rule: AdmitRule::Measured,
            ..Default::default()
        };
        let choice = ParentChoice {
            action: ParentAction::Graft,
            parent: None,
            best: None,
            runner_up: None,
            unready: 0,
            subscriber: 0,
            backed_off: 0,
            stale: 0,
            behind: 0,
            votes: 0,
            parent_have: None,
            parent_push: None,
        };
        let prune = Prune {
            silent: true,
            lossy: false,
            silent_misses: 0,
            since_hit: None,
            miss_rate_ppm: 0,
            expected: 0,
            pushes: 0,
            age: None,
            lag: LagEstimate::default(),
        };
        let round = RequestRound {
            floor: Bin(0),
            cap: 0,
            in_flight: 0,
            room: 0,
            fit: 0,
            candidates: 0,
            requested: 0,
        };
        vec![
            TapKind::Admitted {
                stream: 0,
                why: admission,
            },
            TapKind::Rejected {
                stream: 0,
                why: admission,
            },
            TapKind::Shed {
                stream: 0,
                why: Shed::Silent,
            },
            TapKind::ShedBy { stream: 0 },
            TapKind::Declined { stream: 0 },
            TapKind::ParentChoice { stream: 0, choice },
            TapKind::Pruned {
                stream: 0,
                why: prune,
            },
            TapKind::Switched {
                stream: 0,
                from: PeerKey::default(),
            },
            TapKind::OpenTimeout {
                stream: 0,
                waited: D::ZERO,
            },
            TapKind::HolderJoined { satellite: false },
            TapKind::HolderLeft {
                why: HolderLeft::Idle,
                copies: 0,
                rtt: None,
            },
            TapKind::HolderSilent,
            TapKind::HolderUnserved { reporters: 0 },
            TapKind::SeedBudget {
                cause: BudgetCause::Check,
                budget: 0,
                copies: 0,
                streams: 0,
                capacity: None,
                budget_capacity: None,
                stream_rate: None,
                early_rate: None,
                others: 0,
            },
            TapKind::SeedFirstWave {
                capacity: 0,
                early_rate: 0,
                others: 0,
                neighbours: 0,
                copies: 0,
            },
            TapKind::SeedWindow {
                copies: 0,
                pushed: 0,
                behind: 0,
            },
            TapKind::PushHit {
                bin: Bin(0),
                lag: D::ZERO,
            },
            TapKind::PushLate {
                bin: Bin(0),
                lag: D::ZERO,
            },
            TapKind::PushMiss {
                bin: Bin(0),
                deadline: Time::EPOCH,
                first_seen: Time::EPOCH,
                counted: false,
                lag: LagEstimate::default(),
            },
            TapKind::RequestRound(round),
        ]
    }

    #[test]
    fn an_admission_holds_what_it_compared() {
        let mut why = Admission {
            rule: AdmitRule::Measured,
            extra: true,
            upload_rate: 900_000,
            committed: 600_000,
            others: 100_000,
            stream_rate: 250_000,
            capacity: Some(1_250_000),
            target_permille: 800,
            stream_children: 3,
            holders: 0,
            copies: 0,
            held: 0,
            per_holder: 0,
        };
        let r = record(TapKind::Admitted { stream: 2, why });
        assert_eq!(
            kind_fields(&r),
            own(&[
                ("stream", "2"),
                ("why", "measured"),
                ("extra", "true"),
                ("upload_bps", "900000"),
                ("committed_bps", "600000"),
                ("others_bps", "100000"),
                ("stream_bps", "250000"),
                ("capacity_bps", "1250000"),
                ("target_permille", "800"),
                ("stream_children", "3"),
            ])
        );
        // An adaptive seed's rule: its grant's readings; capacity
        // unmeasured.
        why.rule = AdmitRule::SeedNoCopy;
        why.capacity = None;
        why.holders = 4;
        why.copies = 5;
        why.held = 2;
        why.per_holder = 6;
        let r = record(TapKind::Rejected { stream: 1, why });
        assert_eq!(
            kind_fields(&r),
            own(&[
                ("stream", "1"),
                ("why", "seed_no_copy"),
                ("extra", "true"),
                ("upload_bps", "900000"),
                ("committed_bps", "600000"),
                ("others_bps", "100000"),
                ("stream_bps", "250000"),
                ("target_permille", "800"),
                ("stream_children", "3"),
                ("holders", "4"),
                ("copies", "5"),
                ("held", "2"),
                ("per_holder", "6"),
            ])
        );
        // The share empty while the budget is unmeasured.
        why.per_holder = usize::MAX as u64;
        let r = record(TapKind::Rejected { stream: 1, why });
        assert!(!kind_fields(&r).iter().any(|(c, _)| *c == "per_holder"));
    }

    #[test]
    fn a_shed_holds_its_cause() {
        let why = Shed::Saturated {
            busy: 970,
            committed: 1_500_000,
            others: 200_000,
            capacity: 1_250_000,
            excess: 500_000,
            count: 2,
        };
        let r = record(TapKind::Shed { stream: 3, why });
        assert_eq!(
            kind_fields(&r),
            own(&[
                ("stream", "3"),
                ("why", "saturated"),
                ("committed_bps", "1500000"),
                ("others_bps", "200000"),
                ("capacity_bps", "1250000"),
                ("busy_permille", "970"),
                ("excess_bps", "500000"),
                ("closed", "2"),
            ])
        );
        let r = record(TapKind::Shed {
            stream: 3,
            why: Shed::SeedBudget { room: 2 },
        });
        assert_eq!(
            kind_fields(&r),
            own(&[
                ("stream", "3"),
                ("why", "seed_budget"),
                ("streams_kept", "2")
            ])
        );
        for (why, name) in [(Shed::Silent, "silent"), (Shed::HolderLeft, "holder_left")] {
            let r = record(TapKind::Shed { stream: 3, why });
            assert_eq!(kind_fields(&r), own(&[("stream", "3"), ("why", name)]));
        }
    }

    #[test]
    fn a_parents_shed_or_decline_holds_its_stream() {
        for kind in [
            TapKind::ShedBy { stream: 5 },
            TapKind::Declined { stream: 5 },
        ] {
            assert_eq!(kind_fields(&record(kind)), own(&[("stream", "5")]));
        }
    }

    #[test]
    fn a_parent_check_holds_its_candidates_and_its_parent() {
        let choice = ParentChoice {
            action: ParentAction::Vote,
            parent: Some(PeerKey::default()),
            best: Some((PeerKey::default(), D::from_micros(4_000))),
            runner_up: Some((PeerKey::default(), D::from_micros(9_000))),
            unready: 1,
            subscriber: 2,
            backed_off: 3,
            stale: 4,
            behind: 5,
            votes: 6,
            parent_have: Some(D::from_micros(40_000)),
            parent_push: Some(D::from_micros(55_000)),
        };
        let mut r = record(TapKind::ParentChoice { stream: 3, choice });
        r.runner_up = Some(9);
        r.parent = Some(2);
        assert_eq!(
            kind_fields(&r),
            own(&[
                ("stream", "3"),
                ("action", "vote"),
                ("best_lag_us", "4000"),
                ("runner_up_peer", "9"),
                ("runner_up_lag_us", "9000"),
                ("parent", "2"),
                ("parent_have_us", "40000"),
                ("parent_push_us", "55000"),
                ("unready", "1"),
                ("subscriber", "2"),
                ("backed_off", "3"),
                ("stale", "4"),
                ("behind", "5"),
                ("votes", "6"),
            ])
        );
    }

    #[test]
    fn a_prune_holds_its_rule_and_the_parents_numbers() {
        let why = Prune {
            silent: true,
            lossy: true,
            silent_misses: 6,
            since_hit: Some(D::from_millis(1_500)),
            miss_rate_ppm: 450_000,
            expected: 40,
            pushes: 22,
            age: Some(D::from_millis(2_500)),
            lag: LagEstimate {
                mean: D::from_micros(30_000),
                dev: D::from_micros(5_000),
                peak: D::from_micros(80_000),
                deadline: D::from_micros(120_000),
            },
        };
        let r = record(TapKind::Pruned { stream: 1, why });
        assert_eq!(
            kind_fields(&r),
            own(&[
                ("stream", "1"),
                ("why", "both"),
                ("silent_misses", "6"),
                ("since_hit_us", "1500000"),
                ("miss_rate_ppm", "450000"),
                ("expected", "40"),
                ("pushes", "22"),
                ("age_us", "2500000"),
                ("lag_mean_us", "30000"),
                ("lag_dev_us", "5000"),
                ("lag_peak_us", "80000"),
                ("lag_deadline_us", "120000"),
            ])
        );
        for (silent, lossy, rule) in [(true, false, "silent"), (false, true, "lossy")] {
            let r = record(TapKind::Pruned {
                stream: 1,
                why: Prune {
                    silent,
                    lossy,
                    ..why
                },
            });
            assert!(kind_fields(&r).contains(&("why", rule.to_owned())));
        }
    }

    #[test]
    fn a_switch_names_the_parent_it_replaced_and_an_open_timeout_its_wait() {
        let mut r = record(TapKind::Switched {
            stream: 2,
            from: PeerKey::default(),
        });
        r.parent = Some(3);
        assert_eq!(kind_fields(&r), own(&[("stream", "2"), ("parent", "3")]));
        let r = record(TapKind::OpenTimeout {
            stream: 2,
            waited: D::from_millis(2_100),
        });
        assert_eq!(
            kind_fields(&r),
            own(&[("stream", "2"), ("waited_us", "2100000")])
        );
    }

    #[test]
    fn a_seeds_holder_rows_hold_why_and_what() {
        for (satellite, flag) in [(false, "false"), (true, "true")] {
            let r = record(TapKind::HolderJoined { satellite });
            assert_eq!(kind_fields(&r), own(&[("satellite", flag)]));
        }
        assert_eq!(kind_fields(&record(TapKind::HolderSilent)), own(&[]));
        let r = record(TapKind::HolderLeft {
            why: HolderLeft::PastCopies,
            copies: 3,
            rtt: Some(D::from_micros(21_000)),
        });
        assert_eq!(
            kind_fields(&r),
            own(&[("why", "past_copies"), ("copies", "3"), ("rtt_us", "21000")])
        );
        let r = record(TapKind::HolderUnserved { reporters: 4 });
        assert_eq!(kind_fields(&r), own(&[("reporters", "4")]));
    }

    #[test]
    fn a_seeds_allocation_rows_hold_its_numbers() {
        let mut r = record(TapKind::SeedBudget {
            cause: BudgetCause::Check,
            budget: 12,
            copies: 3,
            streams: 4,
            capacity: Some(1_000_000),
            budget_capacity: Some(900_000),
            stream_rate: Some(31_250),
            early_rate: Some(40_000),
            others: 7_500,
        });
        r.peer = None;
        // Its fields past the common ones: a seed_* row has no peer.
        let own_of = |r: &DecisionRecord| {
            let mut all = fields(&row(r, 0, START));
            assert_eq!(all.remove(0), ("t_ms", "1250".to_owned()));
            assert_eq!(all.remove(0), ("node", "4".to_owned()));
            assert_eq!(all.remove(0), ("n", "0".to_owned()));
            assert_eq!(all.remove(0), ("swarm", "1".to_owned()));
            assert_eq!(all.remove(0).0, "kind");
            all
        };
        assert_eq!(
            own_of(&r),
            own(&[
                ("why", "check"),
                ("others_bps", "7500"),
                ("stream_bps", "31250"),
                ("capacity_bps", "1000000"),
                ("copies", "3"),
                ("per_holder", "4"),
                ("budget", "12"),
                ("budget_capacity_bps", "900000"),
                ("early_bps", "40000"),
            ])
        );
        // A ramp's step, unmeasured: no capacity, no share and no store
        // rate, which it doesn't read.
        r.kind = TapKind::SeedBudget {
            cause: BudgetCause::Ramp,
            budget: 0,
            copies: 2,
            streams: usize::MAX as u64,
            capacity: None,
            budget_capacity: None,
            stream_rate: None,
            early_rate: Some(40_000),
            others: 7_500,
        };
        assert_eq!(
            own_of(&r),
            own(&[
                ("why", "ramp"),
                ("others_bps", "7500"),
                ("copies", "2"),
                ("budget", "0"),
                ("early_bps", "40000"),
            ])
        );
        for (cause, name) in [
            (BudgetCause::RampEnd, "ramp_end"),
            (BudgetCause::Meter, "meter"),
        ] {
            if let TapKind::SeedBudget { cause: c, .. } = &mut r.kind {
                *c = cause;
            }
            assert!(own_of(&r).contains(&("why", name.to_owned())), "{cause:?}");
        }
        r.kind = TapKind::SeedFirstWave {
            capacity: 1_200_000,
            early_rate: 30_000,
            others: 5_000,
            neighbours: 9,
            copies: 4,
        };
        assert_eq!(
            own_of(&r),
            own(&[
                ("others_bps", "5000"),
                ("capacity_bps", "1200000"),
                ("copies", "4"),
                ("early_bps", "30000"),
                ("neighbours", "9"),
            ])
        );
        r.kind = TapKind::SeedWindow {
            copies: 3,
            pushed: 5,
            behind: 1,
        };
        assert_eq!(
            own_of(&r),
            own(&[("copies", "3"), ("pushed", "5"), ("pushed_behind", "1")])
        );
    }

    #[test]
    fn a_push_row_holds_its_chunk_and_its_stream() {
        // Chunk 13 of 8 streams: stream 5.
        for kind in [
            TapKind::PushHit {
                bin: Bin(26),
                lag: D::from_micros(12_500),
            },
            TapKind::PushLate {
                bin: Bin(26),
                lag: D::from_micros(12_500),
            },
        ] {
            assert_eq!(
                kind_fields(&record(kind)),
                own(&[("stream", "5"), ("seq", "13"), ("lag_us", "12500")])
            );
        }
        // Its deadline and first sight in the node's clock, as run time
        // from the stream's start.
        let lag = LagEstimate {
            mean: D::from_micros(30_000),
            dev: D::from_micros(5_000),
            peak: D::from_micros(80_000),
            deadline: D::from_micros(120_000),
        };
        let r = record(TapKind::PushMiss {
            bin: Bin(26),
            deadline: EPOCH + D::from_millis(3_120),
            first_seen: EPOCH + D::from_millis(3_000),
            counted: true,
            lag,
        });
        assert_eq!(
            kind_fields(&r),
            own(&[
                ("stream", "5"),
                ("seq", "13"),
                ("lag_mean_us", "30000"),
                ("lag_dev_us", "5000"),
                ("lag_peak_us", "80000"),
                ("lag_deadline_us", "120000"),
                ("deadline_ms", "1120"),
                ("first_seen_ms", "1000"),
                ("counted", "true"),
            ])
        );
        // A first sight unknown, and a parent gone: their columns empty.
        let mut r = record(TapKind::PushMiss {
            bin: Bin(26),
            deadline: EPOCH + D::from_millis(3_120),
            first_seen: Time::EPOCH,
            counted: false,
            lag,
        });
        r.peer = None;
        let got = fields(&row(&r, 0, START));
        assert!(
            !got.iter()
                .any(|(c, _)| *c == "first_seen_ms" || *c == "peer")
        );
        assert!(got.contains(&("counted", "false".to_owned())));
    }

    #[test]
    fn a_request_round_holds_its_bounds() {
        let r = record(TapKind::RequestRound(RequestRound {
            floor: Bin(40),
            cap: 65_536,
            in_flight: 16_384,
            room: 12,
            fit: 5,
            candidates: 9,
            requested: 3,
        }));
        assert_eq!(
            kind_fields(&r),
            own(&[
                ("floor_seq", "20"),
                ("window_bytes", "65536"),
                ("in_flight_bytes", "16384"),
                ("room", "12"),
                ("fit", "5"),
                ("candidates", "9"),
                ("requested", "3"),
            ])
        );
    }

    #[test]
    fn a_time_before_the_stream_is_negative_and_a_swarm_unnamed_has_no_stream() {
        let mut r = record(TapKind::PushHit {
            bin: Bin(26),
            lag: D::ZERO,
        });
        r.at = Duration::from_millis(1_500);
        r.swarm = None;
        let got = fields(&row(&r, 0, START));
        assert_eq!(got[0], ("t_ms", "-500".to_owned()));
        assert!(!got.iter().any(|(c, _)| *c == "stream" || *c == "swarm"));
        assert!(got.contains(&("seq", "13".to_owned())));
    }
}
