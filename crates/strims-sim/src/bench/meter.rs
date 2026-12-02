// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The upload meter bench: no ppspp machinery, transports and links only.
//!
//! One node under test ([`node`]'s node 0) writes traffic shaped like
//! ppspp's to 1-30 neighbours whose links share its access uplink: as a
//! seed, each signed unit as a burst of chunk frames to each push child at
//! its signing time; as a relay, each frame its feeder pushes it forwarded
//! on arrival; and STATEs, HAVEs (with main's mix), requests, NOT_YETs,
//! pings and answers to its neighbours' pulls. Its meters ([`meters`]) read
//! only what every transport offers ([`meters::Obs`]): the bytes it queued
//! and the link took, the transport's unsent bytes, probes and their
//! echoes, and the neighbours' reports. The first meter drives the copies
//! (children) through main's budget rule ([`meters::Budget`]), the rest
//! read the same observations alongside, and with `record` every
//! observation is logged for replays ([`record`]). A `looped:<path>` meter
//! ([`meters::Looped`]) runs a looped transformer of the weights at the
//! path over the observations' tokens (`strims_ppspp::looped_meter`), and
//! [`Keep::tokens`] dumps the tokens it reads beside the logs ([`dump`]).
//! The `uplink` meter ([`meters::Uplink`]) computes the second net's program
//! over what it keeps of the links itself (`strims_ppspp::uplink_meter`).
//!
//! Apart from the bench, [`inputs`] replays a swarm sim node's meter inputs
//! through candidate meters.
//!
//! A run's condition ([`plan::Condition`]) is drawn from its class and seed,
//! and so is its traffic ([`plan::Traffic`]), so one seed is the same run
//! for every transport, shaper and meter. [`simulate`] runs it on the
//! sim's sockets under the WAN model's window model: TCP, or its data
//! channels sent as Chromium's, Firefox's or str0m's SCTP sends; the node's
//! uplink alone shaped by its condition's bucket ([`plan::Shaper`]).
//!
//! # Truth
//!
//! A reading is scored against the swarm sims' truth
//! (`report::upload_truth`) for the node under test: what it could upload
//! over the second before, in the meters' units, the bytes its runner
//! handed its links (push, answer and control records, [`node::Taken`]).
//! That is what its uplink carries then (its rate's mean, its steps'
//! from their times; a bucket's bursts leave it its rate) less what the
//! uplink charged the competing uploads, times its share of what the link
//! charges it: its transports' bytes over the link's charge of their first
//! transmissions, and its runner's bytes over all its links took (with its
//! probes, echoes and padding), each over its near-saturated windows so far
//! (`report::NEAR_SATURATED` of what the link could carry for it, between
//! samples [`SAMPLE_EVERY`] apart, as the sims' stats samples are), else a
//! full message's share of its transport and 1.
//!
//! [`Truth`] holds it as the run goes. The `oracle` meter reads it at each
//! reading, as the sims' live oracle tells the node, and the run logs it
//! after it is over, both through [`Truth::at`]: so a reading of the
//! oracle is the truth line at its time.
//!
//! # Logs
//!
//! Each node logs JSON lines, times in µs from the bench's start:
//!
//! - node 0: `{"ev":"m","t","meter","cap",..}` each meter's reading every
//!   [`node::TICK`] (`cap` bytes per second, then its diagnostics);
//!   `{"ev":"k","t","copies","budget","children","rate"}` at each budget
//!   check; `{"ev":"b","t","push","answer","control","probe","pad"}` the
//!   bytes its links took each second by class; `{"ev":"o",..}` with
//!   `record` its links, each observation and each reading's context
//!   ([`record`]);
//! - neighbours: `{"ev":"u","unit","at","first","last","bytes"}` a pushed
//!   unit complete (`at` its signing), `{"ev":"a","unit","frame","at","got"}`
//!   an answer;
//! - [`simulate`] adds to node 0's what the link saw: a `{"ev":"drops",..}`
//!   line, `{"ev":"x","t","bytes","cwnd"}` the competing uploads' wire
//!   bytes so far every 100 ms, `{"ev":"q","t","wait"}` its uplink queue
//!   (µs) every 7 ms, `{"ev":"w","t","link","app","resent","runner","taken","window"}`
//!   every [`SAMPLE_EVERY`] the truth's counters so far (what the uplink
//!   charged its own messages, the transports' bytes that went out, the
//!   charge of their resends, the runner's bytes its links took and all
//!   they took) and whether the window to it was near saturation, and
//!   `{"ev":"truth","t","cap","avail","st","sc"}` every [`node::TICK`] the
//!   truth (bytes per second), what the link could carry for it, and its
//!   transport and runner shares (see [Truth](#truth)); the truth lines
//!   close the log.

// The bench's nodes share their state between their tasks on one thread.
#![allow(clippy::disallowed_types)]

pub mod candidates;
pub mod dump;
pub mod inputs;
pub mod meters;
pub mod node;
pub mod plan;
pub mod record;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration as StdDuration;

use strims_base::time::Duration;
use strims_wan::{Access, City, Options, Site};

use crate::bench::{BenchClock, LINGER};
use crate::net::{SendBuffers, SimNet};
use crate::report::{SctpAssocs, available, channel_share, transport_share, upload_truth};
use crate::spec::{Competing, HostSet, HostSpec, Scenario, SendBuffer};
use crate::stats::{MeterSample, gated};
use crate::wan::{Scheduler, SharedWan, sim_time};

use dump::{Dumped, TokenDump};
use node::{NodeSetup, TICK, Taken, bench_links, bench_nodes, nut_links, present_at_start};
use plan::{Condition, Traffic};

/// When the bench starts in the sim, after its links connect.
const SIM_START: StdDuration = StdDuration::from_secs(2);
/// How often the sim samples the node's uplink queue.
const QUEUE_EVERY: StdDuration = StdDuration::from_millis(7);
/// How often the sim samples the truth's counters: a second, the sims'
/// stats samples' default (`Scenario::stats_every`).
pub const SAMPLE_EVERY: StdDuration = StdDuration::from_secs(1);
/// A relay's feeder's uplink.
const FEEDER_UP: u64 = 100 * 125_000;

#[derive(Clone, Copy, Debug)]
struct Clock;

impl BenchClock for Clock {
    fn now_us(&self) -> i64 {
        let t = turmoil::sim_elapsed().unwrap_or_default();
        i64::try_from(t.as_micros()).unwrap_or(i64::MAX)
            - i64::try_from(SIM_START.as_micros()).unwrap_or(0)
    }

    fn time(&self) -> strims_base::time::Time {
        sim_time(turmoil::sim_elapsed().unwrap_or_default())
    }
}

fn std(d: Duration) -> StdDuration {
    StdDuration::from_micros(d.as_micros().max(0).unsigned_abs())
}

/// A mid-run change to the WAN.
enum Event {
    Latency(usize, Duration),
    Freeze(usize),
    Thaw(usize),
}

/// Runs `cond` with `meters` (the driving one first) on the sim. Returns
/// each node's log lines.
pub fn simulate(
    cond: &Condition,
    meters: &[String],
    record: bool,
) -> Result<Vec<Vec<String>>, String> {
    let keep = Keep {
        observations: record,
        ..Keep::default()
    };
    simulate_with(cond, meters, keep).map(|r| r.logs)
}

/// What a run keeps beside its logs.
#[derive(Clone, Copy, Debug, Default)]
pub struct Keep {
    /// Every observation, in node 0's log (`record`).
    pub observations: bool,
    /// The node under test's tokens ([`dump`]).
    pub tokens: bool,
    /// Every node's data channels' SCTP events
    /// ([`Scenario::sctp_log`](crate::Scenario::sctp_log)).
    pub sctp: bool,
}

/// What a run of [`simulate_with`] gives.
#[derive(Clone, Debug, Default)]
pub struct Output {
    /// Each node's log lines.
    pub logs: Vec<Vec<String>>,
    /// With [`Keep::tokens`], the node under test's tokens.
    pub tokens: Option<Dumped>,
    /// With [`Keep::sctp`], each node's associations' events by peer and
    /// link ([`WanHostReport::sctp`](crate::report::WanHostReport::sctp)),
    /// by node; else none.
    pub sctp: Vec<SctpAssocs>,
}

/// Runs `cond` with `meters` (the driving one first) on the sim, keeping
/// what `keep` says, none of which changes the run. Meters that would log under
/// one name are refused ([`meters::distinct_names`]).
pub fn simulate_with(cond: &Condition, meters: &[String], keep: Keep) -> Result<Output, String> {
    meters::distinct_names(meters.iter().map(String::as_str))?;
    let record = keep.observations;
    let traffic = Rc::new(Traffic::new(cond));
    let cond = Rc::new(cond.clone());
    let nodes = bench_nodes(&cond);
    let n = cond.neighbours.len();
    let mut spec = Scenario::new("meter-bench");
    spec.tick = crate::sweep::tick_knob().unwrap_or(spec.tick);
    let quiet = |site: Site| {
        let mut s = site;
        s.profile.jitter = Duration::ZERO;
        s.profile.loss = 0.0;
        s.profile.bursts = None;
        s
    };
    for i in 0..nodes {
        let site = if i == 0 {
            cond.site()
        } else if i <= n {
            let mut s = quiet(Site::new(City::Chicago, Access::Fiber));
            if let Some(d) = cond.neighbours.get(i - 1).and_then(|nb| nb.down) {
                s = s.with_down(d);
            }
            s
        } else {
            quiet(Site::new(City::Chicago, Access::Datacenter).with_up(FEEDER_UP))
        };
        spec.host_at(&format!("n{i}"), site);
    }
    if let Some(h) = spec.hosts.first_mut() {
        h.up_steps = cond
            .up_steps
            .iter()
            .map(|&(at, r)| (SIM_START + std(at), r))
            .collect();
        h.competing = cond
            .compete
            .iter()
            .map(|&(at, len)| Competing {
                start: SIM_START + std(at),
                stop: SIM_START + std(at + len),
                rtt: std(cond.compete_rtt),
            })
            .collect();
    }
    let window = SendBuffer {
        uplink_queue: std(cond.queue),
        window: true,
    };
    spec.send_buffer = Some(window);
    let options = Options {
        jitter: cond.jitter > Duration::ZERO,
        loss: cond.loss > 0.0 || cond.bursts.is_some(),
    };
    spec.wan = Some(options);
    if keep.sctp {
        spec.sctp_log = Some(HostSet::All);
    }
    let segment = spec.segment();
    let end_us = i64::try_from(cond.secs).unwrap_or(0) * 1_000_000;
    strims_node::seed_str0m_thread_rng(cond.seed);
    let mut builder = turmoil::Builder::new();
    builder
        .rng_seed(cond.seed)
        .epoch(std::time::UNIX_EPOCH + StdDuration::from_millis(crate::EPOCH_MS.unsigned_abs()))
        .simulation_duration(SIM_START + StdDuration::from_secs(cond.secs) + LINGER * 2)
        .tick_duration(spec.tick);
    if let Some(seg) = segment {
        builder.tcp_capacity(64 * (64 * 1024usize).div_ceil(seg.max(1)));
    }
    if let Some(p) = cond.transport.profile() {
        builder.tcp_capacity(64 * (64 * 1024usize).div_ceil(p.max_payload));
    }
    let mut sim = builder.build();
    let buffers = SendBuffers::new(window);
    let wan = SharedWan::default();
    let logs: Rc<RefCell<Vec<Vec<String>>>> = Rc::new(RefCell::new(vec![Vec::new(); nodes]));
    let taken = Rc::new(Cell::new(Taken::default()));
    let truth = Rc::new(RefCell::new(Truth::new(
        spec.hosts.first().ok_or("no node under test")?,
        &cond,
    )));
    let tokens = keep.tokens.then(|| {
        let present = present_at_start(&cond, nut_links(&cond));
        Rc::new(RefCell::new(TokenDump::new(&present)))
    });
    for me in 0..nodes {
        let net = SimNet::new(Some(buffers.clone()))
            .with_wan(wan.clone())
            .with_segment(segment);
        let setup = NodeSetup {
            me,
            listen: "0.0.0.0:9000".to_owned(),
            addr: Rc::new(|i| format!("n{i}:9000")),
            cond: cond.clone(),
            traffic: traffic.clone(),
            meters: meters.to_vec(),
            record,
            end_us,
            taken: taken.clone(),
            truth: truth.clone(),
            tokens: tokens.clone(),
        };
        let logs = logs.clone();
        let log: Rc<dyn Fn(String)> = Rc::new(move |line: String| {
            if let Some(l) = logs.borrow_mut().get_mut(me) {
                l.push(line);
            }
        });
        sim.client(format!("n{me}").as_str(), async move {
            node::node(net, Clock, setup, log).await?;
            Ok(())
        });
    }
    let mut sched = Scheduler::new(&sim, &spec, options, cond.seed, Some(buffers))?;
    sched.sample_queues_every(Duration::from(QUEUE_EVERY));
    for (a, b) in bench_links(&cond) {
        let d = if b <= n {
            cond.neighbours
                .get(b - 1)
                .map_or(Duration::ZERO, |nb| nb.delay)
        } else {
            cond.feeder_delay
        };
        sched.set_latency(a, b, d);
    }
    *wan.lock() = Some(sched);
    let mut events: Vec<(StdDuration, Event)> = Vec::new();
    for s in &cond.latency_steps {
        let at = SIM_START + std(s.at);
        for (&l, &d) in s.links.iter().zip(&s.delays) {
            if s.freeze > Duration::ZERO {
                events.push((at, Event::Freeze(l)));
                events.push((at + std(s.freeze), Event::Latency(l, d)));
                events.push((at + std(s.freeze), Event::Thaw(l)));
            } else {
                events.push((at, Event::Latency(l, d)));
            }
        }
    }
    events.sort_by_key(|&(t, _)| t);
    let mut next = 0usize;
    let mut next_sample = SIM_START;
    loop {
        let elapsed = sim.elapsed();
        while let Some((t, e)) = events.get(next) {
            if *t > elapsed {
                break;
            }
            if let Some(s) = wan.lock().as_mut() {
                match *e {
                    Event::Latency(l, d) => s.set_latency(0, l + 1, d),
                    Event::Freeze(l) => s.freeze(0, l + 1),
                    Event::Thaw(l) => s.thaw(0, l + 1),
                }
            }
            next += 1;
        }
        if let Some(s) = wan.lock().as_mut() {
            s.walk(&sim)?;
            // Borrowed between steps alone: the oracle reads it in them.
            let mut live = truth.borrow_mut();
            live.walked(s.competing_log(0));
            if elapsed >= next_sample {
                next_sample += SAMPLE_EVERY;
                let t = taken.get();
                live.sample(MeterSample {
                    t: elapsed,
                    asked: elapsed,
                    link_bytes: s.own_up_bytes(0),
                    app_bytes: s.own_app_bytes(0),
                    resent_bytes: s.own_resent_bytes(0),
                    channel_bytes: Some(t.runner),
                    vnic_bytes: t.all,
                    ..MeterSample::default()
                });
            }
        }
        match sim.step() {
            Ok(true) => break,
            Ok(false) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    drop(sim);
    let report = wan.lock().take().map(|s| s.report(&spec));
    let mut logs = logs.take();
    let start = Duration::from(SIM_START);
    if let (Some(h), Some(l)) = (
        report.as_ref().and_then(|r| r.hosts.first()),
        logs.first_mut(),
    ) {
        l.push(format!(
            r#"{{"ev":"drops","up_packets":{},"queue_drops":{},"competing_drops":{},"acks":{}}}"#,
            h.stats.up_bytes / 1500,
            h.queue_drops,
            h.competing_drops,
            h.acks,
        ));
        for &(t, bytes) in &h.competing {
            let cwnd = h
                .competing_cwnd
                .iter()
                .find(|&&(at, _)| at == t)
                .map_or(0, |&(_, w)| w);
            l.push(format!(
                r#"{{"ev":"x","t":{},"bytes":{bytes},"cwnd":{cwnd}}}"#,
                (t - start).as_micros()
            ));
        }
        for &(t, wait) in &h.up_queue {
            l.push(format!(
                r#"{{"ev":"q","t":{},"wait":{}}}"#,
                (t - start).as_micros(),
                wait.as_micros()
            ));
        }
        truth.borrow().log(cond.secs, l);
    }
    let tokens = tokens.and_then(|d| Rc::try_unwrap(d).ok()).map(|d| {
        let truth = truth.borrow();
        d.into_inner()
            .finish(|us| truth.at(Duration::from_micros(us)))
    });
    if keep.tokens && tokens.is_none() {
        return Err("the token dump is still shared after the run".to_owned());
    }
    let sctp = report
        .filter(|_| keep.sctp)
        .map(|r| r.hosts.into_iter().map(|h| h.sctp).collect())
        .unwrap_or_default();
    Ok(Output { logs, tokens, sctp })
}

/// The node under test's truth as its run goes (see [Truth](#truth)):
/// its uplink's counters sampled every [`SAMPLE_EVERY`], each gated after
/// the sample before it as it is taken (`stats::gated`, as the sims' stats
/// gate theirs), and its competing uploads' log as the run's walk stamps
/// it. A reading at a time sees the samples asked before it and the log
/// stamped before it, which a node's task at that time has (it runs before
/// that time's walk and sample), so the truth read during the run is the
/// one read after it.
pub struct Truth {
    /// The node's host spec, without a rate limit (the bench runs no QoS,
    /// so `host_at`'s 90 % `uplink` isn't the node's) and with its
    /// transport's stack (for the full-message fallback share).
    host: HostSpec,
    /// Times since the sim's start.
    samples: Vec<MeterSample>,
    competing: Vec<(Duration, u64)>,
}

impl Truth {
    fn new(host: &HostSpec, cond: &Condition) -> Truth {
        Truth {
            host: HostSpec {
                uplink: None,
                rtc_stack: cond.transport.profile(),
                ..host.clone()
            },
            samples: Vec::new(),
            competing: Vec::new(),
        }
    }

    /// Takes the competing uploads' log as the walk has stamped it so far,
    /// which only grows.
    fn walked(&mut self, log: &[(Duration, u64)]) {
        if let Some(new) = log.get(self.competing.len()..) {
            self.competing.extend_from_slice(new);
        }
    }

    /// Takes the counters' sample `m`, gated after the one before it.
    fn sample(&mut self, mut m: MeterSample) {
        if let Some(prev) = self.samples.last() {
            let (host, competing) = (&self.host, &self.competing);
            m.gated = gated(prev, &m, |from, to| available(host, competing, from, to));
        }
        self.samples.push(m);
    }

    /// The last sample asked before `t` (since the sim's start).
    fn last_before(&self, t: StdDuration) -> Option<&MeterSample> {
        let k = self.samples.partition_point(|m| m.asked < t);
        k.checked_sub(1).and_then(|i| self.samples.get(i))
    }

    /// The truth at `t`, the bench's time (`report::upload_truth`, bytes
    /// per second): over the second before, from the last sample asked
    /// before `t` and the competing uploads' log stamped before it.
    pub fn at(&self, t: Duration) -> Option<u64> {
        let t = SIM_START + std(t);
        upload_truth(&self.host, self.last_before(t), &self.competing, t)
    }

    /// Logs the samples and the truth at each [`node::TICK`] of a run of
    /// `secs` seconds.
    fn log(&self, secs: u64, log: &mut Vec<String>) {
        let us = |t: StdDuration| t.saturating_sub(SIM_START).as_micros();
        for m in &self.samples {
            log.push(format!(
                r#"{{"ev":"w","t":{},"link":{},"app":{},"resent":{},"runner":{},"taken":{},"window":{}}}"#,
                us(m.asked),
                m.link_bytes,
                m.app_bytes,
                m.resent_bytes,
                m.channel_bytes.unwrap_or(0),
                m.vnic_bytes,
                m.gated.window,
            ));
        }
        let end = Duration::from_secs(i64::try_from(secs).unwrap_or(i64::MAX));
        let mut b = TICK;
        while b <= end {
            let t = SIM_START + std(b);
            let last = self.last_before(t);
            let from = t.saturating_sub(crate::report::TRUTH_WINDOW);
            log.push(format!(
                r#"{{"ev":"truth","t":{},"cap":{},"avail":{},"st":{:.4},"sc":{:.4}}}"#,
                us(t),
                self.at(b).map_or("null".to_owned(), |c| c.to_string()),
                available(&self.host, &self.competing, from, t),
                transport_share(&self.host, last),
                channel_share(last),
            ));
            b += TICK;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use std::collections::BTreeMap;

    use super::plan::{Class, Shaper, Stack, Transport};
    use super::*;

    /// `key`'s number in a log line.
    fn field(line: &str, key: &str) -> Option<f64> {
        let at = line.find(&format!("\"{key}\":"))? + key.len() + 3;
        let rest = line.get(at..)?;
        let end = rest
            .find(|c: char| c != '-' && c != '.' && !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest.get(..end)?.parse().ok()
    }

    #[test]
    fn a_seed_pushes_its_units_and_its_trains_read_its_uplink() {
        let mut c = Condition::draw(Class::Steady, 2, Transport::Tcp, false, Shaper::Off);
        c.secs = 20;
        let meters = ["oracle".to_owned(), "train".to_owned()];
        let logs = simulate(&c, &meters, false).unwrap();
        let units = logs
            .iter()
            .skip(1)
            .flatten()
            .filter(|l| l.contains(r#""ev":"u""#))
            .count();
        assert!(units > 100, "{units}");
        let reads: Vec<f64> = logs[0]
            .iter()
            .filter(|l| l.contains(r#""meter":"train""#) && field(l, "t").is_some_and(|t| t > 1e7))
            .filter_map(|l| field(l, "cap"))
            .collect();
        assert!(!reads.is_empty());
        let mid = reads[reads.len() / 2] / c.up as f64;
        assert!((0.8..1.1).contains(&mid), "{mid}");
        // The same run again is the same run.
        assert_eq!(simulate(&c, &meters, false).unwrap(), logs);
    }

    /// Node 0's `ev` lines of `logs` from `from` µs on: each line's `key`.
    fn series(logs: &[Vec<String>], ev: &str, key: &str, from: f64) -> Vec<(f64, f64)> {
        let head = format!(r#"{{"ev":"{ev}","#);
        logs[0]
            .iter()
            .filter(|l| l.starts_with(&head))
            .filter_map(|l| Some((field(l, "t")?, field(l, key)?)))
            .filter(|&(t, _)| t >= from)
            .collect()
    }

    #[test]
    fn a_cable_bucket_sends_a_short_burst_at_its_peak() {
        let draw = |shaper| {
            let mut c = Condition::draw(Class::Steady, 15, Transport::Tcp, false, shaper);
            c.secs = 20;
            c.copies = Some(vec![(Duration::ZERO, 1)]);
            c
        };
        let meters = ["oracle".to_owned()];
        let most_wait = |logs: &[Vec<String>]| {
            series(logs, "q", "wait", 5e6)
                .into_iter()
                .map(|(_, w)| w)
                .fold(0.0, f64::max)
        };
        let off = simulate(&draw(Shaper::Off), &meters, false).unwrap();
        let c = draw(Shaper::Cable);
        let cable = simulate(&c, &meters, false).unwrap();
        let bucket = c.site().profile.bucket.unwrap();
        let peak = bucket.peak.unwrap() as f64;
        let unit = Traffic::new(&c)
            .units
            .iter()
            .map(plan::Unit::bytes)
            .max()
            .unwrap() as f64;
        assert!(unit * 2.0 < bucket.bytes as f64, "{unit} {bucket:?}");
        // A unit's burst waits its bytes at the rate in the queue without
        // the bucket, and at the peak with it.
        let (at_rate, at_peak) = (unit / c.up as f64 * 1e6, unit / peak * 1e6);
        let (w_off, w_cable) = (most_wait(&off), most_wait(&cable));
        assert!(w_off > 0.5 * at_rate, "{w_off} {at_rate}");
        assert!(w_cable < 1.5 * at_peak, "{w_cable} {at_peak}");
        // The same run again is the same run.
        assert_eq!(simulate(&c, &meters, false).unwrap(), cable);
    }

    #[test]
    fn a_cable_bucket_sends_a_backlog_at_the_uplinks_rate_through_its_steps() {
        let mut c = Condition::draw(Class::Halve, 2, Transport::Tcp, false, Shaper::Cable);
        c.secs = 20;
        let up = c.up;
        c.up_steps = vec![(Duration::from_secs(10), up / 2)];
        c.copies = Some(vec![(Duration::ZERO, c.neighbours.len())]);
        assert_eq!(c.site().profile.bucket.map(|b| b.bytes), Some(up / 8));
        let logs = simulate(&c, &["oracle".to_owned()], false).unwrap();
        let link = series(&logs, "w", "link", 0.0);
        let rate = |a: f64, b: f64| {
            let at = |t: f64| link.iter().find(|&&(x, _)| x >= t * 1e6).unwrap().1;
            (at(b) - at(a)) / (b - a)
        };
        let (before, after) = (rate(4.0, 9.0) / up as f64, rate(14.0, 19.0) / up as f64);
        assert!((0.9..1.02).contains(&before), "{before}");
        assert!((0.45..0.51).contains(&after), "{after}");
        // The truth is the link's rate in the runner's bytes.
        let truth = series(&logs, "truth", "cap", 0.0);
        let at = |t: f64| truth.iter().find(|&&(x, _)| x >= t * 1e6).unwrap().1 / up as f64;
        assert!((0.9..0.97).contains(&at(9.0)), "{}", at(9.0));
        assert!((0.45..0.49).contains(&at(19.0)), "{}", at(19.0));
    }

    /// A data channel whose first chunk is lost, and whose next chunks
    /// arrive before its sender's timer resends it, comes up as the chunk
    /// goes again. On loss's seed 2002 over str0m's channels the index node
    /// 1 writes as it dials (`bench::links`) is lost, and node 0, which reads
    /// each dialer's index before it accepts the next, makes its links once
    /// the index goes again; on seed 2047 over Chromium's, node 0's first
    /// chunk to node 4 is lost. The runs' SCTP logs show it: the link's
    /// receiver takes a later chunk first, and the first only as its sender
    /// resends it. Every neighbour takes units or answers from node 0.
    #[test]
    fn a_channel_whose_first_chunk_is_lost_comes_up() {
        use strims_testbed::sctp::{Dir, What};
        let meters = ["main".to_owned()];
        for (seed, stack, from, to) in [(2002, Stack::Str0m, 1, 0), (2047, Stack::Chromium, 0, 4)] {
            let transport = Transport::Channel(stack);
            let mut c = Condition::draw(Class::Loss, seed, transport, false, Shaper::Cable);
            c.secs = 20;
            let keep = Keep {
                sctp: true,
                ..Keep::default()
            };
            let out = simulate_with(&c, &meters, keep).unwrap();
            let case = format!("{seed} {stack:?}, {from} to {to}");
            // The log changes no run.
            assert_eq!(out.logs, simulate(&c, &meters, false).unwrap(), "{case}");
            // The link's DATA as host `h` logged it going `dir`: each
            // packet's first TSN (0 the link's first chunk) and whether it
            // resent.
            let data = |h: usize, peer: usize, dir: Dir| -> Vec<(i64, bool)> {
                out.sctp[h][&(peer, 0)]
                    .iter()
                    .filter(|e| e.dir == Some(dir))
                    .filter_map(|e| {
                        let again = matches!(e.what, What::Rtx | What::FastRtx);
                        e.tsn.map(|(first, _)| (first, again))
                    })
                    .collect()
            };
            let took = data(to, from, Dir::In);
            let head = &took[..took.len().min(8)];
            // A later chunk reached the receiver first, and no first copy
            // of the first chunk did.
            assert!(
                took.first().is_some_and(|&(tsn, _)| tsn > 0),
                "{case}: {head:?}"
            );
            assert!(
                took.iter().all(|&(tsn, again)| tsn > 0 || again),
                "{case}: {head:?}"
            );
            // The first chunk went again and got through.
            assert!(data(from, to, Dir::Out).contains(&(0, true)), "{case}");
            assert!(took.contains(&(0, true)), "{case}: {head:?}");
            for (i, log) in out.logs.iter().enumerate().skip(1) {
                let took = log
                    .iter()
                    .filter(|l| l.starts_with(r#"{"ev":"u","#) || l.starts_with(r#"{"ev":"a","#))
                    .count();
                assert!(took > 0, "{case}: node {i} took nothing");
            }
        }
    }

    #[test]
    fn the_oracle_reads_the_truth_the_run_logs() {
        let transport = Transport::Channel(Stack::Chromium);
        let mut c = Condition::draw(Class::Compete, 1, transport, false, Shaper::Cable);
        c.secs = 20;
        c.compete = vec![(Duration::from_secs(8), Duration::from_secs(6))];
        let meters = ["oracle".to_owned(), "oracle-static".to_owned()];
        let logs = simulate(&c, &meters, false).unwrap();
        let reads = |meter: &str| -> Vec<(f64, f64)> {
            let tag = format!(r#""meter":"{meter}""#);
            logs[0]
                .iter()
                .filter(|l| l.contains(&tag))
                .filter_map(|l| Some((field(l, "t")?, field(l, "cap")?)))
                .collect()
        };
        let truth = series(&logs, "truth", "cap", 0.0);
        assert_eq!(truth.len(), 200);
        // Every reading is the truth line at its time, the run's end's
        // alone left unread.
        let oracle = reads("oracle");
        for &(t, cap) in truth.iter().filter(|&&(t, _)| t < 20e6) {
            let read = oracle.iter().find(|&&(x, _)| x == t).map(|&(_, r)| r);
            assert_eq!(read, Some(cap), "{t}");
        }
        // The truth takes the shares of the link's charge off the uplink,
        // and the competing upload's charge while it runs.
        let up = c.up as f64;
        let at = |s: f64| truth.iter().find(|&&(x, _)| x >= s * 1e6).unwrap().1 / up;
        assert!((0.85..0.95).contains(&at(7.0)), "{}", at(7.0));
        for s in 9..=13 {
            let x = at(f64::from(s));
            assert!(x < 0.8 * at(7.0), "{s} {x} {}", at(7.0));
        }
        assert!((0.85..0.95).contains(&at(19.0)), "{}", at(19.0));
        // oracle-static reads the nominal uplink throughout.
        assert!(reads("oracle-static").iter().all(|&(_, r)| r == up));
    }

    /// The repository's `hack/looped-meter/<script>`.
    fn tool(script: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../hack/looped-meter")
            .join(script)
    }

    /// `python3 <script> <args>`'s output with `input` on its stdin; `None`
    /// on a machine without python3, which skips the test.
    fn python(script: &str, args: &[&str], input: &str) -> Option<String> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let child = Command::new("python3")
            .arg(tool(script))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                eprintln!("skipped: no python3 ({e})");
                return None;
            }
        };
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{script}: {:?}", out.status);
        Some(String::from_utf8(out.stdout).unwrap())
    }

    /// An empty directory of the test's own.
    fn scratch(name: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("strims-meter-bench-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// `looped:<path>` of hack/looped-meter/sanity.py's weights, written into
    /// `dir`.
    fn sanity_meter(dir: &std::path::Path) -> Option<String> {
        let json = python("sanity.py", &[], &strims_ppspp::looped_meter::schema())?;
        let path = dir.join("sanity.json");
        std::fs::write(&path, json).unwrap();
        Some(format!("looped:{}", path.display()))
    }

    /// `meter`'s readings of `key` in node 0's log.
    fn readings(logs: &[Vec<String>], meter: &str, key: &str) -> Vec<(f64, f64)> {
        let tag = format!(r#""meter":"{meter}""#);
        logs[0]
            .iter()
            .filter(|l| l.contains(&tag))
            .filter_map(|l| Some((field(l, "t")?, field(l, key)?)))
            .collect()
    }

    #[test]
    fn the_sanity_looped_meter_reads_the_write_rate_and_changes_no_run() {
        let dir = scratch("sanity");
        let Some(sanity) = sanity_meter(&dir) else {
            return;
        };
        let mut c = Condition::draw(Class::Steady, 3, Transport::Tcp, false, Shaper::Off);
        c.secs = 20;
        let plain = ["main".to_owned(), "oracle".to_owned()];
        let with = ["main".to_owned(), "oracle".to_owned(), sanity];
        let logs = simulate(&c, &with, false).unwrap();
        // The same run again is the same run.
        assert_eq!(simulate(&c, &with, false).unwrap(), logs);
        // Its lines aside, the run is the run without it.
        let tag = r#""meter":"looped:sanity""#;
        let others: Vec<Vec<String>> = logs
            .iter()
            .map(|l| l.iter().filter(|x| !x.contains(tag)).cloned().collect())
            .collect();
        assert_eq!(others, simulate(&c, &plain, false).unwrap());
        // It reads every 100 ms, as main does, and at each whole second, when
        // its net runs, its reading less 1 is the bytes the links took over
        // the second before, which the bytes lines log.
        let looped = readings(&logs, "looped:sanity", "cap");
        assert_eq!(looped.len(), readings(&logs, "main", "rate").len());
        let at: BTreeMap<i64, f64> = looped.iter().map(|&(t, c)| (t as i64, c)).collect();
        let mut seconds = 0;
        for l in logs[0].iter().filter(|l| l.starts_with(r#"{"ev":"b","#)) {
            let t = field(l, "t").unwrap() as i64;
            let took: f64 = ["push", "answer", "control"]
                .iter()
                .map(|k| field(l, k).unwrap())
                .sum();
            let cap = at[&t];
            assert!((cap - 1.0 - took).abs() < 0.5, "{t}: {cap} {took}");
            seconds += 1;
        }
        assert_eq!(seconds, 19);
    }

    /// The `numeric` rows of a `tokens.py --json` line, each number read by
    /// str's parse (serde_json's reads aren't always the nearest f64).
    fn numeric_rows(line: &str) -> Vec<Vec<f64>> {
        let rows = line.split(r#""numeric": [["#).nth(1).unwrap();
        let rows = rows.split("]]").next().unwrap();
        rows.split("], [")
            .map(|row| row.split(", ").map(|x| x.parse().unwrap()).collect())
            .collect()
    }

    #[test]
    fn meters_that_log_under_one_name_are_refused() {
        let c = Condition::draw(Class::Steady, 1, Transport::Tcp, false, Shaper::Off);
        let meters = [
            "main".to_owned(),
            "looped:a/meter.json".to_owned(),
            "looped:b/meter.json".to_owned(),
        ];
        let err = simulate(&c, &meters, false).unwrap_err();
        assert_eq!(
            err,
            "meters looped:a/meter.json and looped:b/meter.json both log as looped:meter"
        );
        let err = meters::distinct_names(["oracle", "main", "oracle"]).unwrap_err();
        assert_eq!(err, "meter oracle is named twice");
        assert!(meters::distinct_names(["main", "looped:a/x.json", "looped:a/y.json"]).is_ok());
    }

    #[test]
    fn the_token_dump_round_trips_through_tokens_py_and_pairs_the_truth() {
        let dir = scratch("dump");
        let Some(sanity) = sanity_meter(&dir) else {
            return;
        };
        let transport = Transport::Channel(Stack::Chromium);
        let mut c = Condition::draw(Class::Churn, 2, transport, false, Shaper::Cable);
        c.secs = 20;
        let meters = ["main".to_owned(), sanity];
        let keep = Keep {
            tokens: true,
            ..Keep::default()
        };
        let out = simulate_with(&c, &meters, keep).unwrap();
        // Dumping changes no run.
        assert_eq!(out.logs, simulate(&c, &meters, false).unwrap());
        let dumped = out.tokens.unwrap();
        // Five readings a second, from the first.
        assert_eq!(dumped.index.lines().count(), 100);
        dumped.write(&dir).unwrap();
        let dir_arg = dir.to_str().unwrap();
        let json = python("tokens.py", &[dir_arg, "--json"], "").unwrap();
        let schema: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("schema.json")).unwrap())
                .unwrap();
        let nf = schema["numeric"].as_array().unwrap().len();
        let nc = schema["categorical"].as_array().unwrap().len();
        let f64_at = |at: usize| f64::from_le_bytes(dumped.bin[at..at + 8].try_into().unwrap());
        let u32_at = |at: usize| u32::from_le_bytes(dumped.bin[at..at + 4].try_into().unwrap());
        let truth: BTreeMap<i64, Option<f64>> = out.logs[0]
            .iter()
            .filter(|l| l.starts_with(r#"{"ev":"truth","#))
            .map(|l| (field(l, "t").unwrap() as i64, field(l, "cap")))
            .collect();
        let sanity: BTreeMap<i64, String> = out.logs[0]
            .iter()
            .filter(|l| l.contains(r#""meter":"looped:sanity""#))
            .map(|l| {
                let cap = l.split(r#""cap":"#).nth(1).unwrap();
                (
                    field(l, "t").unwrap() as i64,
                    cap.trim_end_matches('}').to_owned(),
                )
            })
            .collect();
        let taken_1s_lg = strims_ppspp::looped_meter::numeric_field("q_taken_1s_lg").unwrap();
        let (mut least, mut most) = (usize::MAX, 0);
        let mut paired = 0;
        for (line, entry) in json.lines().zip(dumped.index.lines()) {
            let r: serde_json::Value = serde_json::from_str(line).unwrap();
            let e: serde_json::Value = serde_json::from_str(entry).unwrap();
            let (t, n) = (e["t"].as_i64().unwrap(), e["n"].as_u64().unwrap() as usize);
            assert_eq!(
                (r["t"].as_i64(), r["n"].as_u64()),
                (Some(t), Some(n as u64))
            );
            least = least.min(n);
            most = most.max(n);
            let num = e["numeric"].as_u64().unwrap() as usize;
            let cat = e["categorical"].as_u64().unwrap() as usize;
            // tokens.py writes each float as its shortest round-trip text,
            // which str's parse reads back exactly.
            let rows = numeric_rows(line);
            assert_eq!(rows.len(), n);
            for (k, row) in rows.iter().enumerate() {
                assert_eq!(row.len(), nf);
                for (f, theirs) in row.iter().enumerate() {
                    let ours = f64_at(num + 8 * (k * nf + f));
                    assert_eq!(
                        ours.to_bits(),
                        theirs.to_bits(),
                        "{t} {k} {f}: {ours} {theirs}"
                    );
                }
            }
            for (k, row) in r["categorical"].as_array().unwrap().iter().enumerate() {
                for (f, x) in row.as_array().unwrap().iter().enumerate() {
                    assert_eq!(x.as_u64(), Some(u64::from(u32_at(cat + 4 * (k * nc + f)))));
                }
            }
            // The truth line at the latest tick at or before the reading.
            let tick = t / 100_000 * 100_000;
            let line = truth.get(&tick).copied().flatten();
            assert_eq!(r["truth"].as_f64(), line, "{t}");
            paired += usize::from(line.is_some());
            // The looped meter read the same tokens at the same time.
            let lg = f64_at(num + 8 * taken_1s_lg);
            let cap = format!("{:.1}", strims_looped::exp2(lg));
            assert_eq!(sanity.get(&t), Some(&cap), "{t}");
        }
        // Every reading but the first, at 0, has a truth line before it.
        assert_eq!(paired, 99);
        eprintln!("tokens per reading: {least}-{most}");
        assert!(least > 20 && most <= strims_ppspp::looped_meter::MAX_TOKENS);
    }
}
