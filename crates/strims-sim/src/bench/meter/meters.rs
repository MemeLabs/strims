// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Upload meters over what every transport offers ([`Obs`]), the
//! references among them ([`Main`], [`Oracle`], [`Nominal`]), the looped
//! transformer meter of a weights file ([`Looped`]), the uplink meter
//! ([`Uplink`]), and the budget their readings drive ([`Budget`]).

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::rc::Rc;

use strims_base::path::{LATEST_MAX_AGE, PathMeter, PathReading, aggregate, latest_excess};
use strims_base::stats::Sma;
use strims_base::time::{Duration, Time};
use strims_ppspp::looped_meter::LoopedMeter;
use strims_ppspp::swarm_controller::legacy::scheduler_peer::push::seed::CUT_UNBOUND;
use strims_ppspp::uplink_meter::UplinkMeter;

use super::Truth;
use super::plan::{Condition, Role};

pub use strims_ppspp::meter_obs::{Class, Ctx, Obs, Report, UnitReport};

/// A meter's reading: the uplink it reads, bytes per second, and what it
/// read it from.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    pub capacity: Option<f64>,
    pub diag: Vec<(Cow<'static, str>, f64)>,
}

/// An upload meter.
pub trait Meter {
    fn name(&self) -> &str;
    fn observe(&mut self, now: Time, obs: &Obs<'_>);
    fn reading(&mut self, now: Time, ctx: &Ctx) -> Reading;
    /// Padding the meter asks for now, per link (driving meter only).
    fn padding(&mut self, _now: Time, _ctx: &Ctx) -> Vec<(usize, u64)> {
        Vec::new()
    }
    /// Copies (children) past the budget's the meter asks for now, a probe
    /// with real media (driving meter only).
    fn extra_copies(&mut self, _now: Time, _ctx: &Ctx) -> usize {
        0
    }
    /// Whether a run it drives has the cut of a node's budget that the uplink
    /// meter drives, which can be forgotten ([`Budget::lowered`]), as its
    /// [`Ctx::cut`]: the run's own, its recorded and its dumped ones, and those
    /// of its shadows that say so too. Any other reads by the first fall
    /// ([`Budget::cut`]), as main's window is cut, whose [`SEED_GROWTH`] holds
    /// from then on.
    fn forgets_cut(&self) -> bool {
        false
    }
}

/// The meters by name, for `cond` on `links` links, the bench started at
/// `start`, its node's truth so far `truth`.
pub fn build(
    name: &str,
    cond: &Condition,
    links: usize,
    start: Time,
    truth: &Rc<RefCell<Truth>>,
) -> Result<Box<dyn Meter>, String> {
    Ok(match name {
        // Main told its site's uplink, as STRIMS_SIM_KNOWN_UPLINK tells it.
        "main-known" => Box::new(Main::new(links, Some(cond.up_top() as f64))),
        "oracle" => Box::new(Oracle {
            truth: truth.clone(),
            start,
        }),
        "oracle-static" => Box::new(Nominal(cond.up_top())),
        _ => return of_links(name, &super::node::present_at_start(cond, links)),
    })
}

/// The meters by name that read nothing but their links' observations, on
/// links present at the start as `present` says.
pub fn of_links(name: &str, present: &[bool]) -> Result<Box<dyn Meter>, String> {
    Ok(match name {
        "main" => Box::new(Main::new(present.len(), None)),
        "gcc" => Box::new(super::candidates::Gcc::new()),
        "uplink" => Box::new(Uplink(UplinkMeter::new(present))),
        _ => {
            if let Some(path) = name.strip_prefix("looped:") {
                return Ok(Box::new(Looped::load(Path::new(path), present)?));
            }
            if let Some(d) = super::candidates::Train::parse(name) {
                return Ok(Box::new(d));
            }
            return Err(format!("no meter {name}"));
        }
    })
}

/// The name the meter [`build`] makes of `name` logs: `looped:<path>`'s is
/// `looped:<the file's stem>`, every other meter's its own.
pub fn logged_name(name: &str) -> Cow<'_, str> {
    match name.strip_prefix("looped:") {
        Some(path) => Cow::Owned(format!("looped:{}", stem(Path::new(path)))),
        None => Cow::Borrowed(name),
    }
}

/// Refuses `names` if two of them log under one name ([`logged_name`]):
/// two weights files of one stem, say, or a meter named twice. In one run
/// their lines couldn't be told apart, and as drivers their runs would
/// share a directory.
pub fn distinct_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    let mut seen: BTreeMap<Cow<'a, str>, &'a str> = BTreeMap::new();
    for name in names {
        let logged = logged_name(name);
        if let Some(&first) = seen.get(&logged) {
            return Err(if first == name {
                format!("meter {name} is named twice")
            } else {
                format!("meters {first} and {name} both log as {logged}")
            });
        }
        seen.insert(logged, name);
    }
    Ok(())
}

fn stem(path: &Path) -> String {
    path.file_stem().map_or_else(
        || path.display().to_string(),
        |s| s.to_string_lossy().into_owned(),
    )
}

/// The looped transformer meter ([`LoopedMeter`]) over a weights file
/// (`looped:<path>`), read at every reading as the others are: its net runs
/// every [`PERIOD`](strims_ppspp::looped_meter::PERIOD) and its reading
/// holds between, its readout past the first output logged as `out1`,
/// `out2`, ... .
pub struct Looped {
    name: String,
    meter: LoopedMeter,
}

impl Looped {
    /// The meter of the weights at `path` over links present at the start
    /// as `present` says.
    pub fn load(path: &Path, present: &[bool]) -> Result<Looped, String> {
        let at = path.display();
        let json = std::fs::read_to_string(path).map_err(|e| format!("{at}: {e}"))?;
        let meter = LoopedMeter::new(&json, present).map_err(|e| format!("{at}: {e}"))?;
        Ok(Looped {
            name: format!("looped:{}", stem(path)),
            meter,
        })
    }
}

impl Meter for Looped {
    fn name(&self) -> &str {
        &self.name
    }

    fn observe(&mut self, now: Time, obs: &Obs<'_>) {
        self.meter.observe(now, obs);
    }

    fn reading(&mut self, now: Time, ctx: &Ctx) -> Reading {
        let capacity = self.meter.reading(now, ctx);
        let diag = self
            .meter
            .outputs()
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, &v)| (Cow::Owned(format!("out{i}")), v))
            .collect();
        Reading { capacity, diag }
    }
}

/// The uplink meter ([`UplinkMeter`]), read as the looped one is: its
/// program runs every [`PERIOD`](strims_ppspp::looped_meter::PERIOD) and its
/// reading holds between. It logs what the last reading made of its inputs
/// ([`Trace`](strims_ppspp::uplink_meter::program::Trace)) as `out1`, ...,
/// under the looped meter's names since a replay's readings may hold no
/// other keys (`hack/looped-meter/replay_dev.py`'s tests). In log₂ of bytes
/// per second but for `out6`:
///
/// - `out1`: `dl`, what the node delivered over 1.9 s.
/// - `out2`: `hold`, the copies' capacity.
/// - `out3`: `cap`, what the units' level is believed up to.
/// - `out4`: `level`, the uplink the units read; left out where no link
///   counts.
/// - `out5`: `estimate`, what the units and the hold read, queue or none.
/// - `out6`: `queue`, 1 where it read a standing queue, else 0.
pub struct Uplink(UplinkMeter);

impl Meter for Uplink {
    fn name(&self) -> &str {
        "uplink"
    }

    fn forgets_cut(&self) -> bool {
        true
    }

    fn observe(&mut self, now: Time, obs: &Obs<'_>) {
        self.0.observe(now, obs);
    }

    fn reading(&mut self, now: Time, ctx: &Ctx) -> Reading {
        let capacity = self.0.reading(now, ctx);
        let diag = self.0.trace().map_or_else(Vec::new, |t| {
            [
                ("out1", Some(t.dl)),
                ("out2", Some(t.hold)),
                ("out3", Some(t.cap)),
                ("out4", t.level),
                ("out5", Some(t.estimate)),
                ("out6", Some(f64::from(u8::from(t.queue)))),
            ]
            .into_iter()
            .filter_map(|(k, v)| Some((Cow::Borrowed(k), v?)))
            .collect()
        });
        Reading { capacity, diag }
    }
}

/// The truth at each reading ([`Truth::at`]), as the swarm sims' live
/// oracle (`STRIMS_SIM_KNOWN_UPLINK`) tells the node it: from the samples
/// of the node's counters taken before the reading and the competing
/// uploads' charge so far. It reads the truth the bench logs and scores
/// readings against.
pub struct Oracle {
    truth: Rc<RefCell<Truth>>,
    start: Time,
}

impl Meter for Oracle {
    fn name(&self) -> &str {
        "oracle"
    }

    fn observe(&mut self, _now: Time, _obs: &Obs<'_>) {}

    fn reading(&mut self, now: Time, _ctx: &Ctx) -> Reading {
        Reading {
            capacity: self.truth.borrow().at(now - self.start).map(|c| c as f64),
            diag: Vec::new(),
        }
    }
}

/// The site's nominal uplink at every reading (`oracle-static`): its
/// highest rate, its start's or a step's ([`Condition::up_top`]), in its
/// access link's bytes. It follows no step and takes off neither the
/// competing upload nor the transports' and the runner's shares of the
/// link's charge: a reference at or over the truth.
pub struct Nominal(u64);

impl Meter for Nominal {
    fn name(&self) -> &str {
        "oracle-static"
    }

    fn observe(&mut self, _now: Time, _obs: &Obs<'_>) {}

    fn reading(&mut self, _now: Time, _ctx: &Ctx) -> Reading {
        Reading {
            capacity: Some(self.0 as f64),
            diag: Vec::new(),
        }
    }
}

/// The node's budget from a meter's reading, as main's adaptive seed
/// takes it: every [`ALLOC_CHECK_INTERVAL`], once the stream was measured
/// for [`ALLOC_MEASURE`], the copies [`ALLOC_UTILIZATION`] of the reading
/// pays for at a copy's rate, one at least, taken when they rise or fall
/// past [`OVER_BUDGET`]. A relay takes as many children. The copies are the
/// budget's, whoever is there to take them.
#[derive(Clone, Debug, Default)]
pub struct Budget {
    pub budget: usize,
    pub measured: bool,
    /// Lowered at least once.
    pub cut: bool,
    /// Cut as a node's is that the uplink meter drives
    /// ([`strims_ppspp::uplink_meter::node`]): lowered to fewer copies, and not
    /// by the rate alone, until it has paid for as many as there are present
    /// neighbours, of whom there may be none, for [`CUT_UNBOUND`]. Its copies
    /// in effect are what it pays for: it has no window. They are whole, so
    /// whatever lowers it takes one, and a reading that falls within a copy,
    /// which lowers the slots of a node's and cuts nothing, leaves it as it is.
    pub lowered: bool,
    /// The rate it was last set at, and when it last bound the copies.
    rate: f64,
    bound_at: Option<Time>,
    measuring_since: Option<Time>,
    next_check: Option<Time>,
}

pub const ALLOC_UTILIZATION: f64 = 0.7;
pub const ALLOC_CHECK_INTERVAL: Duration = Duration::SECOND;
pub const ALLOC_MEASURE: Duration = Duration::from_secs(2);
pub const OVER_BUDGET: f64 = 0.1;

impl Budget {
    /// Whether a check is due.
    pub fn due(&self, now: Time) -> bool {
        self.next_check.is_none_or(|t| now >= t)
    }

    /// The [`Ctx::cut`] of a meter that takes one that can be forgotten, or of
    /// another.
    pub fn is_cut(&self, forgets: bool) -> bool {
        if forgets { self.lowered } else { self.cut }
    }

    /// Checks the budget on `capacity` at `rate` a copy, `present` neighbours
    /// there to take them. Returns the copies.
    pub fn check(&mut self, now: Time, capacity: Option<f64>, rate: f64, present: usize) -> usize {
        self.next_check = Some(now + ALLOC_CHECK_INTERVAL);
        if rate > 0.0 && self.measuring_since.is_none() {
            self.measuring_since = Some(now);
        }
        let measuring = self
            .measuring_since
            .is_some_and(|s| now - s >= ALLOC_MEASURE);
        if let Some(cap) = capacity.filter(|_| measuring && rate > 0.0) {
            let pays = |rate: f64| (((cap * ALLOC_UTILIZATION).max(0.0) / rate) as usize).max(1);
            let target = pays(rate);
            let least = self.budget as f64 * (1.0 - OVER_BUDGET);
            let falls = self.measured && (target as f64) < least;
            if !self.measured || target > self.budget || falls {
                self.cut |= falls;
                self.lowered |= falls && (pays(self.rate) as f64) < least;
                (self.budget, self.rate) = (target, rate);
            }
            self.measured = true;
        }
        if self.measured && self.budget < present {
            self.bound_at = Some(now);
        }
        self.lowered &= self.bound_at.is_some_and(|t| now - t < CUT_UNBOUND);
        if self.measured { self.budget.max(1) } else { 1 }
    }
}

// Main's upload meter (strims-ppspp's runner and push scheduler), ported.

const MIN_BUSY: f64 = 0.05;
const SATURATED_BUSY: f64 = 0.5;
const QUEUE_FORMING: Duration = Duration::from_millis(10);
const QUEUE_FORMED: Duration = Duration::from_millis(25);
const RELAY_FLOOR: f64 = 32_000.0;
const RELAY_GROWTH: f64 = 4.0;
const RELAY_GROWTH_FORMING: f64 = 1.5;
const SEED_GROWTH: f64 = 1.5;
const DRAIN_QUEUE: Duration = Duration::from_millis(50);
const DRAIN_PROBE: f64 = 0.25;
const DRAIN_PROBE_PERIOD: Duration = Duration::from_secs(10);
const APP_LIMITED_QUEUED: u64 = 16 * 1024;
const HELD_SHARE: f64 = 0.5;
const HELD_QUEUE: Duration = Duration::from_millis(50);
const HELD_SPAN: Duration = Duration::from_millis(500);
const LATEST_FLOOR_SPAN: Duration = Duration::SECOND;
const PEAK_SPAN: Duration = Duration::from_secs(10);

fn takes_drained(drained: Option<f64>, delivered: f64, waited: bool, own_queued: u64) -> bool {
    delivered > 0.0
        && (waited || own_queued >= APP_LIMITED_QUEUED || drained.is_some_and(|d| delivered >= d))
}

fn window(link: Option<PathReading>) -> f64 {
    link.map_or(0.0, |r| {
        r.rate.unwrap_or(0) as f64 * r.base.map_or(0.0, |b| b.as_secs_f64())
    })
}

fn holds_back(link: Option<PathReading>, queued_for: Duration, best: [f64; 2]) -> bool {
    let Some(r) = link else {
        return false;
    };
    let w = window(Some(r));
    let other = if w >= best[0] { best[1] } else { best[0] };
    queued_for >= HELD_SPAN
        && w < HELD_SHARE * other
        && r.base.is_some()
        && (r.latest_excess() >= HELD_QUEUE || r.excess().is_some_and(|e| e >= HELD_QUEUE))
}

#[derive(Debug)]
struct UploadMeter {
    busy_since: Option<Time>,
    busy: Sma,
    budget_busy: Sma,
    budget_since: Option<Time>,
    bytes: Sma,
    queue_delay: Option<Duration>,
    latest_delay: Option<Duration>,
    excesses: Vec<Duration>,
    latest_history: VecDeque<(Time, Duration)>,
    delivered: f64,
    drained: Option<(f64, Time)>,
    standing: bool,
    written_peak: Option<(f64, Time)>,
}

/// What [`UploadMeter::info`] reads, as main's `UploadInfo`.
#[derive(Clone, Copy, Debug, Default)]
struct UploadInfo {
    hint: Option<f64>,
    rate: u64,
    busy: f64,
    budget_busy: f64,
    latest_delay: Option<Duration>,
    latest_floor: Option<Duration>,
    drained: Option<f64>,
    draining: bool,
    written_peak: f64,
}

impl UploadInfo {
    fn bounded_capacity(&self, queue: Option<Duration>, most: f64) -> Option<f64> {
        let queue = queue.unwrap_or(Duration::ZERO);
        let growth = if queue < QUEUE_FORMING {
            most
        } else if queue < QUEUE_FORMED {
            RELAY_GROWTH_FORMING.min(most)
        } else {
            1.0
        };
        let wrote = self.written_peak.max(self.rate as f64).max(RELAY_FLOOR);
        self.capacity_within(growth * wrote)
    }

    fn capacity_within(&self, bound: f64) -> Option<f64> {
        let measured =
            (self.rate > 0).then(|| (self.rate as f64 / self.busy.max(MIN_BUSY)).min(bound));
        match (measured, self.hint) {
            (Some(m), Some(h)) if self.busy >= SATURATED_BUSY => Some(m.min(h)),
            (_, Some(h)) => Some(h),
            (_, None) if self.draining => self.drained,
            (Some(m), None) => Some(self.drained.map_or(m, |d| m.min(d))),
            (None, None) => None,
        }
    }
}

impl UploadMeter {
    fn new() -> UploadMeter {
        UploadMeter {
            busy_since: None,
            busy: Sma::new(20, Duration::from_millis(100), Time::EPOCH),
            budget_busy: Sma::new(20, Duration::from_millis(100), Time::EPOCH),
            budget_since: None,
            bytes: Sma::new(20, Duration::from_millis(100), Time::EPOCH),
            queue_delay: None,
            latest_delay: None,
            excesses: Vec::new(),
            latest_history: VecDeque::new(),
            delivered: 0.0,
            drained: None,
            standing: false,
            written_peak: None,
        }
    }

    fn update_queue_delay(&mut self, paths: &[Option<PathReading>], now: Time) {
        self.excesses.clear();
        self.excesses
            .extend(paths.iter().filter_map(|p| p.as_ref()?.excess()));
        self.queue_delay = aggregate(&mut self.excesses);
        self.latest_delay = latest_excess(paths.iter().filter_map(|p| *p), now, &mut self.excesses);
        if let Some(d) = self.latest_delay {
            self.latest_history.push_back((now, d));
        }
        while self
            .latest_history
            .front()
            .is_some_and(|&(t, _)| now - t > LATEST_FLOOR_SPAN)
        {
            self.latest_history.pop_front();
        }
        self.delivered = paths
            .iter()
            .filter_map(|p| *p)
            .filter(|r| r.age(now) <= LATEST_MAX_AGE)
            .filter_map(|r| r.rate)
            .sum::<u64>() as f64;
        self.standing = self.queue_delay.is_some_and(|d| d >= DRAIN_QUEUE);
        if self.standing {
            let delivered: u64 = paths.iter().filter_map(|p| p.as_ref()?.rate).sum();
            let own: u64 = paths.iter().filter_map(|p| p.as_ref()?.queued).sum();
            let waited = self.busy.rate(Duration::SECOND, now) > 0;
            let drained = self.drained.map(|(d, _)| d);
            if takes_drained(drained, delivered as f64, waited, own) {
                self.drained = Some((delivered as f64, now));
            }
        }
    }

    fn observe(&mut self, now: Time, backlog: bool, budget: bool) {
        if let Some(t) = self.busy_since {
            let d = (now - t).as_nanos();
            if d > 0 {
                self.busy.add(d as u64, now);
            }
        }
        if let Some(t) = self.budget_since {
            let d = (now - t).as_nanos();
            if d > 0 {
                self.budget_busy.add(d as u64, now);
            }
        }
        self.budget_since = budget.then_some(now);
        self.busy_since = backlog.then_some(now);
    }

    fn info(&mut self, now: Time) -> UploadInfo {
        let busy = self.busy.rate(Duration::SECOND, now) as f64 / 1e9;
        let budget_busy = self.budget_busy.rate(Duration::SECOND, now) as f64 / 1e9;
        let rate = self.bytes.rate(Duration::SECOND, now);
        match self.written_peak {
            Some((peak, at)) if now - at <= PEAK_SPAN && peak > rate as f64 => {}
            _ => self.written_peak = Some((rate as f64, now)),
        }
        UploadInfo {
            hint: None,
            written_peak: self.written_peak.map_or(0.0, |(peak, _)| peak),
            rate,
            busy: busy.clamp(0.0, 1.0),
            budget_busy: budget_busy.clamp(0.0, 1.0),
            latest_delay: self.latest_delay,
            latest_floor: self.latest_history.iter().map(|&(_, d)| d).min(),
            drained: self.drained.map(|(c, at)| {
                c * (1.0
                    + DRAIN_PROBE * (now - at).as_secs_f64() / DRAIN_PROBE_PERIOD.as_secs_f64())
            }),
            draining: self.standing && self.drained.is_some_and(|(_, at)| at == now),
        }
    }
}

#[derive(Debug, Default)]
struct MainLink {
    path: PathMeter,
    /// Runner bytes queued and not yet taken.
    pending: u64,
    queued_since: Option<Time>,
}

/// Main's meter: vnic's path measure of each link, and the runner's upload
/// meter over them, read as the seed's budget (`seed_capacity`) or a
/// relay's admission (`relay_capacity`) reads it.
pub struct Main {
    name: &'static str,
    links: Vec<MainLink>,
    up: UploadMeter,
    hint: Option<f64>,
}

impl Main {
    /// With `hint`, the capacity the driver knows.
    pub fn new(links: usize, hint: Option<f64>) -> Main {
        Main {
            name: if hint.is_some() { "main-known" } else { "main" },
            links: (0..links).map(|_| MainLink::default()).collect(),
            up: UploadMeter::new(),
            hint,
        }
    }

    fn paths(&self, now: Time) -> Vec<Option<PathReading>> {
        self.links.iter().map(|l| l.path.reading(now)).collect()
    }

    fn observe_upload(&mut self, now: Time) {
        let paths = self.paths(now);
        let mut best = [0.0f64; 2];
        for p in &paths {
            let w = window(*p);
            if w > best[0] {
                best = [w, best[0]];
            } else if w > best[1] {
                best[1] = w;
            }
        }
        let (mut backlog, mut budget) = (false, false);
        for (l, p) in self.links.iter().zip(&paths) {
            let Some(since) = l.queued_since.filter(|_| l.pending > 0) else {
                continue;
            };
            backlog = true;
            budget |= !holds_back(*p, now - since, best);
        }
        self.up.observe(now, backlog, budget);
    }
}

impl Meter for Main {
    fn name(&self) -> &str {
        self.name
    }

    fn observe(&mut self, now: Time, obs: &Obs<'_>) {
        match *obs {
            Obs::Queued {
                link, bytes, class, ..
            } if class.runner() => {
                if let Some(l) = self.links.get_mut(link) {
                    if l.pending == 0 {
                        l.queued_since = Some(now);
                    }
                    l.pending += bytes;
                }
                self.observe_upload(now);
            }
            Obs::Taken {
                link, bytes, class, ..
            } => {
                if let Some(l) = self.links.get_mut(link) {
                    l.path.wrote(bytes, class != Class::Probe);
                    if class.runner() {
                        l.pending = l.pending.saturating_sub(bytes);
                    }
                }
                if class.runner() {
                    self.up.bytes.add(bytes, now);
                }
                self.observe_upload(now);
            }
            Obs::Dropped { link, bytes } => {
                if let Some(l) = self.links.get_mut(link) {
                    l.pending = l.pending.saturating_sub(bytes);
                }
                self.observe_upload(now);
            }
            Obs::Probe { link, nonce } => {
                if let Some(l) = self.links.get_mut(link) {
                    l.path.probe(nonce, now);
                }
            }
            Obs::Echo { link, nonce } => {
                if let Some(l) = self.links.get_mut(link) {
                    let _ = l.path.echo(nonce, now);
                }
            }
            _ => {}
        }
    }

    fn reading(&mut self, now: Time, ctx: &Ctx) -> Reading {
        self.observe_upload(now);
        let paths = self.paths(now);
        self.up.update_queue_delay(&paths, now);
        let info = UploadInfo {
            hint: self.hint,
            ..self.up.info(now)
        };
        let capacity = match ctx.role {
            // An adaptive seed's budget reads the busy time without the
            // links that hold their data back.
            Role::Seed => {
                let most = if ctx.cut { SEED_GROWTH } else { RELAY_GROWTH };
                UploadInfo {
                    busy: info.budget_busy,
                    ..info
                }
                .bounded_capacity(info.latest_floor, most)
            }
            Role::Relay => info.bounded_capacity(info.latest_delay, RELAY_GROWTH),
        };
        let ms = |d: Option<Duration>| d.map_or(-1.0, |d| d.as_secs_f64() * 1000.0);
        Reading {
            capacity,
            diag: vec![
                ("rate".into(), info.rate as f64),
                ("busy".into(), info.busy),
                ("budget_busy".into(), info.budget_busy),
                ("floor_ms".into(), ms(info.latest_floor)),
                ("latest_ms".into(), ms(info.latest_delay)),
                ("drained".into(), info.drained.unwrap_or(-1.0)),
                ("peak".into(), info.written_peak),
            ],
        }
    }
}

/// vnic's rule for when a link probes: with a frame the owners fill once
/// [`PROBE_INTERVAL`](strims_base::path::PROBE_INTERVAL) has passed since
/// the last probe, if they wrote
/// [`BUSY_BYTES`](strims_base::path::BUSY_BYTES) since, or
/// [`QUIET_PROBE_INTERVAL`](strims_base::path::QUIET_PROBE_INTERVAL) if
/// they wrote less; never with [`MAX_PROBES`](strims_base::path::MAX_PROBES)
/// unanswered.
#[derive(Debug, Default)]
pub struct Prober {
    links: Vec<PathMeter>,
    nonce: u32,
}

impl Prober {
    pub fn new(links: usize) -> Prober {
        Prober {
            links: (0..links).map(|_| PathMeter::new()).collect(),
            nonce: 0x1000,
        }
    }

    /// Counts bytes into `link`'s stream.
    pub fn wrote(&mut self, link: usize, bytes: u64, data: bool) {
        if let Some(m) = self.links.get_mut(link) {
            m.wrote(bytes, data);
        }
    }

    /// A probe's nonce if one is due on `link` with a frame written now.
    pub fn due(&mut self, link: usize, now: Time) -> Option<u32> {
        let m = self.links.get_mut(link)?;
        if !m.probe_due(now, strims_base::path::PROBE_INTERVAL) {
            return None;
        }
        self.nonce = self.nonce.wrapping_add(0x9e37_79b9);
        Some(self.nonce)
    }

    /// The probe went out.
    pub fn probed(&mut self, link: usize, nonce: u32, now: Time) {
        if let Some(m) = self.links.get_mut(link) {
            m.probe(nonce, now);
        }
    }

    pub fn echo(&mut self, link: usize, nonce: u32, now: Time) {
        if let Some(m) = self.links.get_mut(link) {
            let _ = m.echo(nonce, now);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)]

    use super::*;

    /// A budget's copies and whether it is lowered at each of its checks, a
    /// second apart from 2 s on: of the copies its reading pays for at a rate
    /// of 1 kB/s and half a one, the rate, and the neighbours there.
    fn checked(checks: &[(usize, f64, usize)]) -> Vec<(usize, bool)> {
        let of: Vec<_> = checks
            .iter()
            .map(|&(pays, rate, present)| (pays as f64 + 0.5, rate, present))
            .collect();
        checked_at(&of)
    }

    /// [`checked`] of the copies and parts of one that the reading pays for.
    fn checked_at(checks: &[(f64, f64, usize)]) -> Vec<(usize, bool)> {
        let mut b = Budget::default();
        let at = |s: i64| Time::EPOCH + Duration::from_secs(s);
        for s in 0..2 {
            b.check(at(s), None, 1_000.0, 0);
        }
        let mut cut = false;
        checks
            .iter()
            .zip(2..)
            .map(|(&(pays, rate, present), s)| {
                let capacity = pays * 1_000.0 / ALLOC_UTILIZATION;
                let before = b.budget;
                let copies = b.check(at(s), Some(capacity), rate, present);
                // Main's stays cut from its first fall on.
                cut |= copies < before;
                assert_eq!((copies, b.cut), (b.budget, cut));
                (copies, b.lowered)
            })
            .collect()
    }

    #[test]
    fn a_budget_is_lowered_by_its_reading_while_it_binds() {
        let of = |pays, present| (pays, 1_000.0, present);
        // Measured first, at a fall within OVER_BUDGET and at a rise it isn't.
        let mut checks = vec![of(10, 12), of(9, 12), of(12, 12)];
        assert_eq!(checked(&checks), [(10, false), (10, false), (12, false)]);
        // Nor where it pays for more than there are to take.
        checks.extend([of(16, 12), of(16, 12), of(14, 12)]);
        assert!(!checked(&checks)[5].1);
        // It is from a fall that binds on, whatever is read after ...
        checks.extend([of(6, 12), of(12, 12), of(6, 12), of(11, 12)]);
        assert!(checked(&checks)[6..].iter().all(|c| c.1));
        // ... to the second check it doesn't bind at, as many neighbours left
        // as it pays for, or none.
        for left in [11, 5, 0] {
            let mut checks = checks.clone();
            checks.extend([of(11, left), of(11, left), of(11, 12)]);
            let got = checked(&checks);
            assert_eq!(got[10..], [(11, true), (11, false), (11, false)]);
        }
        // At one copy too.
        for left in [1, 0] {
            let checks = [(3, 2), (1, 2), (1, 2), (1, left), (1, left)];
            let got = checked(&checks.map(|(pays, present)| of(pays, present)));
            let cut: Vec<_> = got.iter().map(|c| c.1).collect();
            assert_eq!(cut, [false, true, true, true, false], "{left}");
        }
        // Its copies are the budget's, whoever is there.
        assert_eq!(checked(&[of(10, 0), of(10, 3)]), [(10, false); 2]);
    }

    #[test]
    fn a_budget_is_lowered_only_to_fewer_copies() {
        let read = |pays: &[f64]| {
            let of: Vec<_> = pays.iter().map(|&pays| (pays, 1_000.0, 20)).collect();
            checked_at(&of)
        };
        // Within a copy a reading falls by over a tenth and lowers nothing: to
        // the half past the whole ones that the meter's hold pays for, to a
        // whole one, or under one.
        for (pays, copies) in [
            (vec![1.95, 1.5, 1.95, 1.01, 0.2, 1.8, 1.4], 1),
            (vec![2.95, 2.5, 2.05], 2),
            (vec![3.95, 3.5, 3.05], 3),
        ] {
            assert_eq!(read(&pays), vec![(copies, false); pays.len()], "{pays:?}");
        }
        // It does as it takes one.
        for (from, to, copies) in [(2.95, 1.95, 1), (2.1, 1.5, 1), (3.95, 2.95, 2)] {
            let got = read(&[from, from, to]);
            assert_eq!(got[2], (copies, true), "{from} to {to}");
            assert!(!got[1].1);
        }
    }

    #[test]
    fn the_uplink_meter_alone_takes_a_cut_that_is_forgotten() {
        for (name, forgets) in [("uplink", true), ("main", false), ("gcc", false)] {
            let m = of_links(name, &[true]).map(|m| m.forgets_cut());
            assert_eq!(m, Ok(forgets), "{name}");
        }
        let b = Budget {
            cut: true,
            ..Budget::default()
        };
        assert_eq!([true, false].map(|f| b.is_cut(f)), [false, true]);
    }

    #[test]
    fn a_budget_is_not_lowered_by_its_rate() {
        let read = |pays, rate| checked(&[(12, 1_000.0, 20), (pays, rate, 20)])[1];
        assert_eq!(read(12, 2_000.0), (6, false));
        assert_eq!(read(6, 1_000.0), (6, true));
        assert_eq!(read(6, 1_500.0), (4, true));
        // Nor by a reading that falls with it.
        assert_eq!(read(6, 500.0), (13, false));
        // From then on it is by the reading's fall at that rate.
        let checks = [(12, 1e3, 20), (12, 2e3, 20), (12, 2e3, 20), (6, 2e3, 20)];
        let got = checked(&checks);
        assert_eq!(got[1..], [(6, false), (6, false), (3, true)]);
    }
}
