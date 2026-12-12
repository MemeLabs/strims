// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Measures of the upload meter and of lag over a stream's length, and the
//! run's one-line JSON row (`STRIMS_SIM_ROWS=1`, and a sim farm job's).
//!
//! - **buckets** ([`Report::buckets`]): a swarm's stream in [`BUCKET`]s of
//!   stream time from its start.
//! - **seeds** ([`Report::seeds`]): the swarms' seeds.
//! - **meter readings**: the capacity the node's upload meter reads, the one
//!   its role and `NodeConfig::upload_meter` pick (`UplinkReadings::capacity`,
//!   [`MeterSample::capacity`]), a seed's too, ÷ the host's uplink at each
//!   sample while a swarm streams ([`Report::meter_readings`]): its median
//!   per bucket over the seeds' samples and the populations'
//!   (`meter_bucket_seeds`, `meter_bucket_accepting`, ...), and how it
//!   tracked changes (`meter_off_drop_seeds`, ..., below).
//! - **populations** ([`Report::populations`]): the first swarm's honest
//!   viewers that accepted a subscription (`accepting`), that pushed a
//!   chunk to a subscriber (`delivering`) and that never accepted one
//!   (`others`), each classed over the run: the meter's p10/p50/p90 over
//!   their samples in the seed meter's window ([`Report::window_readings`];
//!   `meter_accepting_p10`, ...), their counts (`n_accepting`, ...), their
//!   bucket medians, their overhead (`ovh_accepting_p50`, ...), and over
//!   the two the queue-delay readings' accuracy and their standing queue
//!   (`standing_accepting`, `standing_delivering`).
//! - **seed meter** ([`Report::seed_meter`]): the first swarm's seed's
//!   meter readings from the end of the startup phase to the stream's end
//!   ([`Report::seed_meter_window`]), their p10/p50/p90
//!   (`meter_seed_p10`, ...), and the reading an adaptive seed's budget was
//!   measured from ([`MeterSample::budget_capacity`]) ÷ the uplink over the
//!   same samples once measured (`meter_budget_seed_p10`, ...): of the busy
//!   time's meter one of its own, as the first wave's
//!   `seed_first_wave_capacity` is, which is unbounded, of either meter until
//!   it shows the uplink. A sample whose truth is
//!   0 (an outage) has no ratio: the share of the window's samples that are such
//!   (`meter_seed_outage_share`) and the meter's capacity in bytes per
//!   second at them (`meter_seed_outage_over_bps_p50`, `_p90`) are its own
//!   ([`Report::seed_outages`]).
//! - **standing queue** ([`Report::standing_queue`]): the share of a set of
//!   hosts' uplink queue samples, while a swarm streams, that wait longer
//!   than [`STANDING_QUEUE`] (WAN mode).
//! - **declines** ([`Report::declined`]): the STREAM_REQUESTs the first
//!   swarm's honest viewers declined, and those declined idle, in a sample
//!   in which the viewer wrote under half of what it could upload then.
//! - **tracking** ([`Report::tracking`]): after each change of a host's
//!   available upload while a swarm streams (a step of its uplink's rate,
//!   a competing upload's start or stop, or an outage's start or end), the
//!   share of the meter's samples until the host's next change, or the
//!   stream's end, that read more than [`TRACK_BAND`] off what was
//!   available, every sample where nothing was and every sample without a
//!   reading counting off. A meter that swings between true and far off
//!   reads off for as long as it swings, where the time until it first
//!   reads true would turn on chance.
//! - **lag after changes** ([`Report::lag_after_changes`]): the lag of the
//!   frames a swarm's seed wrote in the [`AFTER_CHANGE`] after each drop, or
//!   each rise, of its available upload.
//! - **queueing delay accuracy** ([`Report::queue_delay_accuracy`]): the
//!   meter's queueing delay against the standing queue on the host's
//!   uplink, the least wait of the WAN model's queue over the last
//!   [`STANDING_WINDOW`], and whether the delay reads past a threshold
//!   exactly when the uplink stayed busy throughout that window (WAN
//!   mode). vnic's queued bytes, which read the queue as it is rather than
//!   its floor, are also scored against the wait at the moment
//!   ([`QueueTruth`]). The row's `<reading>_err_<role>_ms`,
//!   `<reading>_fp_<role>` and `<reading>_fn_<role>` score the meter's
//!   delay (`qd`), vnic's path excess (`qdv`) and queued time (`qdb`)
//!   against the standing queue, and the queued time (`qdbi`) and the
//!   latest round trips' excess (`qdl`) against the wait at the moment. A
//!   reading is positive from [`QUEUE_DELAY_THRESHOLD_MS`]; the truth is
//!   positive from [`SATURATED_STANDING_MS`] for the standing queue (an
//!   uplink that never emptied: a standing queue of 5 to 80 ms is a
//!   positive the reading must read 80 ms for) and from the same 80 ms for
//!   the wait at the moment. `fp` is the share of the truth's negatives
//!   read positive, `fn` the share of its positives read negative.
//! - **network construction**, over the honest viewers (every swarm's
//!   viewers whose [`HostClass`] is honest) from [`NET_WARM`] on: their
//!   link counts at each stats sample ([`Report::link_counts`]); the links
//!   they made and lost per minute ([`Report::link_churn`]); and, in
//!   rounds of one second of stats samples, the shares of them with no
//!   honest neighbour (eclipsed: hostile and infrastructure hosts don't
//!   count) and with no path to their swarm's seed through honest hosts
//!   (cut off) ([`Report::eclipse`]).
//! - **relays and holders**, over the first swarm's honest viewers' transfer
//!   samples in the seed meter's window: the share of them at which the
//!   viewer had a push subscriber ([`Report::relay_share`]), and of the
//!   intervals between consecutive ones at both of which it held a whole
//!   copy from the seed, the share in which its on-time pushes met under
//!   `HOLDER_WHOLE` of the push deadlines that came due
//!   ([`Report::holder_short`]). Beside them,
//!   the share of the seed's chunks that answered requests
//!   ([`Report::seed_pull_share`]), and a media swarm's lag from each
//!   chunk's signing ([`Report::signed_lag`]).
//! - **stripes, regions and cross traffic**, over honest viewers and the
//!   frames written from their swarm's start to its stop: per munro a
//!   viewer read whole, its slowest frame's lag ([`Report::stripe_lags`]);
//!   in WAN mode, the lag per region of the viewers' sites
//!   ([`Report::region_lags`]); and a second swarm's delivery and lag
//!   ([`Report::cross`]).
//! - **series** (`Report::series_data`): with transfer samples, a swarm's run
//!   second by second from its stream's start to the run's end, which the
//!   tables carry ([`Report::write_tables`]) for
//!   `hack/simlab/verdict.py`'s collapse verdicts: each viewer's lag and
//!   frames read, the viewers' pushes, prunes and parents, and the seed's
//!   meter, uplink and copies.
//! - **clock skew** ([`Report::clock_classes`]): with
//!   [`Scenario::clock_skew`](crate::Scenario::clock_skew), the hosts'
//!   clock offsets per [`SkewClass`], and the largest.
//! - **arrivals and departures** ([`crate::arrivals`]): with either, the
//!   measures follow each viewer's own stay ([`Report::presence`]): the
//!   frames it is owed ([`Report::owed`]), the rates per minute it was there for
//!   ([`Report::viewer_minutes`]), its link counts and depths from its own
//!   arrival; every join's time to its first frame and to catching up
//!   ([`Report::joins`]); and how the viewers that stayed came through the
//!   departures ([`Report::departure_recovery`]). Without them the row
//!   reads as it always has, and the new columns are left out.

use std::collections::BTreeMap;
use std::time::Duration;

use sha2::{Digest, Sha256};
use strims_base::stats::sketch;

use crate::fields::{JsonRow, RowInt, RowInts, RowNum, RowNums, RowText, cols};
use crate::report::{
    HostReport, Percentiles, Report, ViewerReport, available, competing_before, competing_charge,
    spearman,
};
use crate::skew::SkewClass;
use crate::spec::{HostClass, HostIx};
use crate::stats::{MeterSample, WindowSamples};
use crate::stream::CAUGHT_UP_MS;
use crate::tables::ms_since;
use strims_ppspp::ChannelMetrics;
use strims_testbed::transfer::TransferSample;
use strims_wan::playout::{self, DELAYS_MS, Totals};

/// Tree depth counts from this long after a stream starts, or a viewer
/// arrives.
const DEPTH_WARM: Duration = Duration::from_secs(10);
/// The share of the push deadlines that come due in an interval between
/// samples that a viewer holding a whole copy from the seed must meet with
/// on-time pushes to count as whole in it ([`Report::holder_short`]).
const HOLDER_WHOLE: f64 = 0.95;
/// A swarm's joins ([`Report::joins`]): how many, and the ms each took to
/// its first frame and to catch up, ascending, of those that did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Joins {
    pub n: u64,
    pub first: Vec<u64>,
    pub caught_up: Vec<u64>,
}

/// How the viewers that stayed came through departures
/// ([`Report::departure_recovery`]), from the departures' window's opening
/// on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recovery {
    /// The viewers measured, and those of them whose last stats sample had
    /// no link to a host of the swarm still there (a static topology links
    /// nothing anew).
    pub stayed: usize,
    pub stranded: usize,
    /// The worst lag of their reads.
    pub peak_ms: u32,
    /// Over the stream's seconds, the seconds' lag's excess over
    /// [`CAUGHT_UP_MS`], summed (ms × s), and the time to the end of the
    /// last second it was over (zero if none was); `censored` if that was
    /// the stream's last, so they never recovered in it.
    pub excess_ms_s: u64,
    pub recover_ms: u64,
    pub censored: bool,
}

impl Joins {
    /// The `p`-th percentile of `v`, which is sorted, read through the
    /// sketch ([`sketch::percentile`]).
    pub fn at(v: &[u64], p: u32) -> Option<u64> {
        sketch::percentile(v, p)
    }
}
/// The network measures start this long into the run, once the first
/// links had their time to form.
pub const NET_WARM: Duration = Duration::from_secs(10);
/// The row's peer exchange columns, by `ExchangeOutcome` name.
const EXCHANGE_COLS: [(RowInt, &str); 7] = [
    (RowInt::ExchConnected, "Connected"),
    (RowInt::ExchRemoteConnected, "RemoteConnected"),
    (RowInt::ExchAnswered, "Answered"),
    (RowInt::ExchRejected, "Rejected"),
    (RowInt::ExchNotConnected, "NotConnected"),
    (RowInt::ExchFailed, "Failed"),
    (RowInt::ExchTimedOut, "TimedOut"),
];

/// The width of the stream-time buckets.
pub const BUCKET: Duration = Duration::from_secs(30);
/// Streams longer than this get a line of per-bucket measures in the
/// summary.
pub const LONG_STREAM: Duration = Duration::from_secs(120);
/// The standing queue at a moment is the least uplink wait over this long
/// before it, the meter's own window for a recent round trip.
pub const STANDING_WINDOW: Duration = Duration::from_secs(3);
/// The threshold [`Report::row`] judges the queueing delay's errors at.
pub const QUEUE_DELAY_THRESHOLD_MS: u32 = 80;
/// An uplink whose least wait over the window is at least this never
/// emptied in it: it was saturated.
pub const SATURATED_STANDING_MS: u32 = 5;
/// What [`Report::queue_delay_accuracy`] scores a reading against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueTruth {
    /// The standing queue, the least wait over [`STANDING_WINDOW`]: a
    /// positive is an uplink that never emptied in it.
    Standing,
    /// The wait at the moment: a positive is one of at least the
    /// threshold.
    Instant,
}

/// An uplink queue that waits longer than this stands.
pub const STANDING_QUEUE: strims_base::time::Duration =
    strims_base::time::Duration::from_millis(50);
/// A meter reading tracks the available upload within this share of it.
pub const TRACK_BAND: f64 = 0.2;
/// How long after a change of the seed's available upload its frames count
/// toward [`Report::lag_after_changes`].
pub const AFTER_CHANGE: Duration = Duration::from_secs(30);

/// One change of a host's available upload and how its meter followed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tracking {
    pub host: HostIx,
    /// When the change came, since the start of the run.
    pub at: Duration,
    /// Whether the rate fell.
    pub drop: bool,
    /// The share of the meter's samples until the next change that read
    /// more than [`TRACK_BAND`] off, every one where the link carried
    /// nothing for the host (its truth 0) and every one without a reading
    /// counting off.
    pub off: f64,
}

/// A swarm's honest viewers in its two populations
/// ([`Report::populations`]), each classed over the run, a viewer in
/// both or in neither, and the others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Populations {
    /// Those that accepted a subscription as a parent at least once.
    pub accepting: Vec<HostIx>,
    /// Those that pushed a chunk to a subscriber at least once.
    pub delivering: Vec<HostIx>,
    /// Those that never accepted one.
    pub others: Vec<HostIx>,
}

/// p10, p50 and p90 of `v` (0 when empty), which is sorted.
/// Which hosts reach `from` through honest hosts over the round's links
/// `g` (by host: its neighbours), `from` and the end host aside.
fn honest_reach(g: &[Vec<HostIx>], honest: &[bool], from: HostIx) -> Vec<bool> {
    let mut seen = vec![false; g.len()];
    let mut queue = vec![from];
    if let Some(s) = seen.get_mut(from) {
        *s = true;
    }
    while let Some(h) = queue.pop() {
        if h != from && !honest.get(h).copied().unwrap_or(false) {
            continue;
        }
        for &x in g.get(h).into_iter().flatten() {
            if let Some(s) = seen.get_mut(x)
                && !*s
            {
                *s = true;
                queue.push(x);
            }
        }
    }
    seen
}

/// The `p`th percentile of sorted `v`, read through the sketch
/// ([`sketch::percentile`]); None for none.
fn percentile(v: &[f64], p: u8) -> Option<f64> {
    sketch::percentile(v, u32::from(p))
}

/// The p10, p50 and p90 of `v` (sorted here), as [`percentile`] reads
/// them; 0 for none.
fn deciles(v: &mut [f64]) -> [f64; 3] {
    v.sort_by(f64::total_cmp);
    [10, 50, 90].map(|p| percentile(v, p).unwrap_or(0.0))
}

impl Report {
    /// Swarm `swarm`'s stream in [`BUCKET`]s from its start, the last cut at
    /// its stop.
    pub fn buckets(&self, swarm: usize) -> Vec<(Duration, Duration)> {
        let Some(s) = self.scenario.swarms.get(swarm) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut t = s.start;
        while t < s.stop {
            let end = (t + BUCKET).min(s.stop);
            out.push((t, end));
            t = end;
        }
        out
    }

    /// The lag of the frames of `swarm` written in `[from, to)` of run
    /// time, over every viewer.
    pub fn lag_between(&self, swarm: usize, from: Duration, to: Duration) -> Percentiles {
        self.lag_within(swarm, &[(from, to)])
    }

    /// The lag of the frames of `swarm` written in any of `spans` of run
    /// time, over every viewer.
    pub fn lag_within(&self, swarm: usize, spans: &[(Duration, Duration)]) -> Percentiles {
        if self.scenario.swarms.get(swarm).is_none() {
            return Percentiles::default();
        }
        let ranges: Vec<_> = spans
            .iter()
            .map(|&(from, to)| self.frames_between(swarm, from, to))
            .collect();
        Percentiles::of(
            self.viewers
                .iter()
                .filter(|v| v.swarm == swarm)
                .flat_map(|v| v.stats.lags.iter())
                .filter(|(seq, _)| ranges.iter().any(|r| r.contains(seq)))
                .map(|&(_, l)| l),
        )
    }

    /// The lag of the frames of `swarm` written in `[from, to)` of run
    /// time, over its viewers among `hosts`.
    pub fn lag_of_between(
        &self,
        swarm: usize,
        hosts: &[HostIx],
        from: Duration,
        to: Duration,
    ) -> Percentiles {
        if self.scenario.swarms.get(swarm).is_none() {
            return Percentiles::default();
        }
        let range = self.frames_between(swarm, from, to);
        Percentiles::of(
            self.viewers
                .iter()
                .filter(|v| v.swarm == swarm && hosts.contains(&v.host))
                .flat_map(|v| v.stats.lags.iter())
                .filter(|(seq, _)| range.contains(seq))
                .map(|&(_, l)| l),
        )
    }

    /// The lag from their unit's signing of the media chunks of `swarm`
    /// its honest viewers read, the reads the row's honest lag counts
    /// (chunks written from the stream's start to its stop): each read's
    /// time, its chunk's first byte's time plus its lag, less the chunk's
    /// signing ([`MediaLog::signed`]), in ms. The row's `signed_lag_p50_ms`
    /// and `signed_lag_p99_ms`; `None` without media or a signed chunk
    /// read.
    ///
    /// [`MediaLog::signed`]: crate::report::MediaLog::signed
    pub fn signed_lag(&self, swarm: usize) -> Option<Percentiles> {
        let s = self.scenario.swarms.get(swarm)?;
        let m = self.media.get(swarm)?.as_ref()?;
        let honest = self.honest_viewers();
        let range = self.frames_between(swarm, s.start, s.stop);
        let lags: Vec<u32> = self
            .viewers
            .iter()
            .filter(|v| v.swarm == swarm && honest.contains(&v.host))
            .flat_map(|v| v.stats.lags.iter())
            .filter(|(seq, _)| range.contains(seq))
            .filter_map(|&(seq, lag)| {
                let i = usize::try_from(seq).ok()?;
                let first = *m.times.get(i)?;
                let signed = (*m.signed.get(i)?)?;
                let read = first.saturating_add(u64::from(lag));
                Some(u32::try_from(read.saturating_sub(signed)).unwrap_or(u32::MAX))
            })
            .collect();
        (!lags.is_empty()).then(|| Percentiles::of(lags))
    }

    /// Per honest viewer of frame swarm `swarm` and munro it read every
    /// frame of, of the frames written from the stream's start to its stop
    /// (those the row's honest lag counts), the lag of the munro's slowest
    /// frame at its first read, sorted: the row's `stripe_p90_ms` and
    /// `stripe_p99_ms`. A munro is the stream's `chunks_per_signature`
    /// chunks, and a write is whole munros, every frame of it carrying the
    /// write's time, so each frame's lag runs from its munro's publication
    /// and the slowest is the one whose stripe came in last (a viewer reads
    /// in order: the munro's last). Empty for a media swarm, whose units
    /// hold no fixed run of frames, and for a swarm whose writes aren't
    /// whole munros of whole frames.
    pub fn stripe_lags(&self, swarm: usize) -> Vec<u32> {
        let Some(s) = self.scenario.swarms.get(swarm) else {
            return Vec::new();
        };
        if self.media.get(swarm).is_some_and(Option::is_some) {
            return Vec::new();
        }
        let o = s
            .options
            .clone()
            .assign_defaults(&strims_ppspp::SwarmOptions::default_options());
        let frame = crate::stream::FRAME_LEN;
        let bytes = o.chunk_size * o.chunks_per_signature;
        let frames = (bytes / frame) as u64;
        if frames == 0
            || !bytes.is_multiple_of(frame)
            || !s.frames_per_write.is_multiple_of(frames as usize)
        {
            return Vec::new();
        }
        let range = self.frames_between(swarm, s.start, s.stop);
        let mut out = Vec::new();
        for v in self
            .viewers
            .iter()
            .filter(|v| v.swarm == swarm && self.class(v.host) == HostClass::Honest)
        {
            let mut first: BTreeMap<u64, u32> = BTreeMap::new();
            for &(seq, lag) in v.stats.lags.iter().filter(|(q, _)| range.contains(q)) {
                first.entry(seq).or_insert(lag);
            }
            let mut munro: Option<(u64, u64, u32)> = None;
            for (&seq, &lag) in &first {
                let m = seq / frames;
                match &mut munro {
                    Some((at, n, max)) if *at == m => {
                        *n += 1;
                        *max = (*max).max(lag);
                    }
                    _ => {
                        out.extend(munro.filter(|&(_, n, _)| n == frames).map(|(_, _, l)| l));
                        munro = Some((m, 1, lag));
                    }
                }
            }
            out.extend(munro.filter(|&(_, n, _)| n == frames).map(|(_, _, l)| l));
        }
        out.sort_unstable();
        out
    }

    /// In WAN mode, the lag of the frames swarm `swarm`'s honest viewers read
    /// of those written from its stream's start to its stop, per region of
    /// the viewers' sites (`strims_wan::Region`): the row's
    /// `worst_region_p99_ms` is the highest p99. Empty outside WAN mode.
    pub fn region_lags(&self, swarm: usize) -> BTreeMap<strims_wan::Region, Percentiles> {
        let Some(s) = self.scenario.swarms.get(swarm) else {
            return BTreeMap::new();
        };
        if self.scenario.wan.is_none() {
            return BTreeMap::new();
        }
        let range = self.frames_between(swarm, s.start, s.stop);
        let mut by: BTreeMap<strims_wan::Region, Vec<u32>> = BTreeMap::new();
        for v in self
            .viewers
            .iter()
            .filter(|v| v.swarm == swarm && self.class(v.host) == HostClass::Honest)
        {
            let Some(site) = self.scenario.hosts.get(v.host).and_then(|h| h.site) else {
                continue;
            };
            by.entry(site.city.region()).or_default().extend(
                v.stats
                    .lags
                    .iter()
                    .filter(|(seq, _)| range.contains(seq))
                    .map(|&(_, l)| l),
            );
        }
        by.into_iter()
            .map(|(r, lags)| (r, Percentiles::of(lags)))
            .collect()
    }

    /// With a second swarm (cross traffic on the first's links and
    /// uplinks), its honest viewers' delivery ([`Report::delivery_of`]) and
    /// the lag of the frames they read of those written from its stream's
    /// start to its stop: the row's `cross_delivery`, `cross_p50_ms` and
    /// `cross_p99_ms`. `None` without a second swarm.
    pub fn cross(&self) -> Option<(f64, Percentiles)> {
        let s = self.scenario.swarms.get(1)?;
        let honest = self.honest_in(1);
        Some((
            self.delivery_of(1, &honest),
            self.lag_of_between(1, &honest, s.start, s.stop),
        ))
    }

    /// The lag per [`bucket`](Report::buckets).
    pub fn lag_buckets(&self, swarm: usize) -> Vec<Percentiles> {
        self.buckets(swarm)
            .into_iter()
            .map(|(a, b)| self.lag_between(swarm, a, b))
            .collect()
    }

    /// How long host `h` was there while the first swarm streamed
    /// ([`Report::presence`]).
    pub fn streamed(&self, h: HostIx) -> Duration {
        let Some(spec) = self.scenario.swarms.first() else {
            return Duration::ZERO;
        };
        let (arrive, leave) = self.presence(h);
        leave.min(spec.stop).saturating_sub(arrive.max(spec.start))
    }

    /// The minutes of run `hosts` were there for, summed
    /// ([`Report::presence`]): the run's length each without arrivals or
    /// departures.
    pub fn viewer_minutes(&self, hosts: &[HostIx]) -> f64 {
        if !self.scenario.profiled() {
            return hosts.len() as f64 * self.scenario.duration.as_secs_f64() / 60.0;
        }
        let ms: u128 = hosts
            .iter()
            .map(|&h| {
                let (a, b) = self.presence(h);
                b.saturating_sub(a).as_millis()
            })
            .sum();
        ms as f64 / 60_000.0
    }

    /// Whether host `h` was there at `t`, for `warm` at least
    /// ([`Report::presence`]).
    fn there(&self, h: HostIx, t: Duration, warm: Duration) -> bool {
        let arrive = self
            .scenario
            .hosts
            .get(h)
            .and_then(|s| s.arrive_at)
            .unwrap_or_default();
        t >= arrive + warm && self.departure(h).is_none_or(|(at, _)| t < at)
    }

    /// `swarm`'s honest viewers' first joins, or with `rejoins` their later
    /// ones (each a restart's): the ms from the join to its first frame and
    /// to its first under [`CAUGHT_UP_MS`], a join's clock starting when it
    /// opened its reader or the stream started, whichever came last.
    pub fn joins(&self, swarm: usize, rejoins: bool) -> Joins {
        let start = self
            .scenario
            .swarms
            .get(swarm)
            .map_or(0, |s| s.start.as_millis() as u64);
        let mut out = Joins::default();
        for jn in self
            .viewers
            .iter()
            .filter(|v| v.swarm == swarm && self.class(v.host) == HostClass::Honest)
            .flat_map(|v| match rejoins {
                false => v
                    .stats
                    .joins
                    .first()
                    .map(std::slice::from_ref)
                    .unwrap_or_default(),
                true => v.stats.joins.get(1..).unwrap_or_default(),
            })
        {
            out.n += 1;
            let from = jn.start_ms.max(start);
            out.first
                .extend(jn.first_frame_ms.map(|t| t.saturating_sub(from)));
            out.caught_up
                .extend(jn.caught_up_ms.map(|t| t.saturating_sub(from)));
        }
        out.first.sort_unstable();
        out.caught_up.sort_unstable();
        out
    }

    /// The row's playback columns: per delay `D` of [`DELAYS_MS`], `swarm`'s viewers' playouts of what they
    /// read ([`playout::play`], the tables' `stalls`), each viewer from its
    /// playback's start to its last frame's play, or its departure if that
    /// came first ([`Totals`]): the stalls per minute played
    /// (`stalls_per_min_D`), the share of it stalled (`stalled_share_D`),
    /// and the mean ms from each one's join (its reader's start, or the
    /// stream's if later, as [`Report::joins`] times it) to its playback's
    /// start (`startup_ms_D`): every viewer's, then the honest viewers'
    /// (`_honest`) and with hostile hosts theirs (`_dishonest`).
    fn playback_cols(&self, swarm: usize, j: &mut JsonRow) {
        let Some(spec) = self.scenario.swarms.get(swarm) else {
            return;
        };
        let start = spec.start;
        let viewers: Vec<&ViewerReport> =
            self.viewers.iter().filter(|v| v.swarm == swarm).collect();
        let hostile = (0..self.hosts.len()).any(|h| matches!(self.class(h), HostClass::Hostile(_)));
        let mut totals = [[Totals::default(); DELAYS_MS.len()]; 3];
        for v in viewers {
            let reads = self.read_rows(v);
            let join = v
                .stats
                .joins
                .first()
                .map_or(Duration::ZERO, |jn| Duration::from_millis(jn.start_ms));
            let join = ms_since(join.max(start), start);
            let left = self.departure(v.host).map(|(at, _)| ms_since(at, start));
            let plays = DELAYS_MS.map(|d| playout::play(&reads, d));
            // Every viewer's, then its population's.
            let pop = match self.class(v.host) {
                HostClass::Honest => Some(1),
                HostClass::Hostile(_) => Some(2),
                HostClass::Infra => None,
            };
            for (k, t) in totals.iter_mut().enumerate() {
                if k == 0 || Some(k) == pop {
                    for (t, p) in t.iter_mut().zip(&plays) {
                        t.add(p, join, left);
                    }
                }
            }
        }
        for (who, t) in totals.iter().enumerate() {
            let suffix = match who {
                0 => "",
                1 => "_honest",
                _ if hostile => "_dishonest",
                _ => continue,
            };
            for (t, d) in t.iter().zip(DELAYS_MS) {
                if let Some(x) = t.stalls_per_min() {
                    j.num(RowNum::stalls_per_min_delay_pop(d, suffix), x);
                }
                if let Some(x) = t.stalled_share() {
                    j.num(RowNum::stalled_share_delay_pop(d, suffix), x);
                }
                if let Some(x) = t.startup_ms() {
                    j.int(RowInt::startup_ms_delay_pop(d, suffix), x.max(0) as u64);
                }
            }
        }
    }

    /// The row's columns of a run with arrivals or departures:
    /// - `arrived_honest`, `arrived_dishonest`: the honest and, with hostile
    ///   hosts, the hostile viewers that arrived after the run's start
    ///   ([`HostSpec::arrive_at`](crate::HostSpec::arrive_at));
    ///   `departed_honest`, `departed_dishonest`, those that left for good;
    /// - over the honest viewers' first joins ([`Report::joins`]), the ms
    ///   to its first frame (`join_p50_ms`, `join_p90_ms`; `join_unread`,
    ///   the joins that read nothing) and to catching up
    ///   (`caught_up_p50_ms`, `caught_up_p90_ms`; `caught_up_never`);
    /// - the honest viewers' push parents that departed
    ///   ([`Report::parent_losses`], counted per departure: `parent_lost`)
    ///   and the streams they parented (`parent_lost_streams`), and how
    ///   long the viewers took to notice (`parent_lost_noticed_p50_ms`,
    ///   `parent_lost_noticed_p90_ms`; `parent_lost_unnoticed`, never);
    /// - with departures, the stayers' recovery
    ///   ([`Report::departure_recovery`]): `depart_stayed`,
    ///   `depart_stranded`, `depart_lag_peak_ms`,
    ///   `depart_excess_lag_area_ms_s`, `depart_recover_ms` and
    ///   `depart_recover_censored`.
    fn audience_cols(&self, swarm: usize, j: &mut JsonRow) {
        let viewers = self
            .scenario
            .swarms
            .get(swarm)
            .map_or(&[][..], |s| &s.viewers[..]);
        let honest = |h: &&HostIx| self.class(**h) == HostClass::Honest;
        let arrived: Vec<HostIx> = viewers
            .iter()
            .copied()
            .filter(|&h| {
                self.scenario
                    .hosts
                    .get(h)
                    .is_some_and(|x| x.arrive_at.is_some())
            })
            .collect();
        let departed: Vec<HostIx> = viewers
            .iter()
            .copied()
            .filter(|&h| self.departure(h).is_some())
            .collect();
        j.int(
            RowInt::ArrivedHonest,
            arrived.iter().filter(honest).count() as u64,
        )
        .int(
            RowInt::DepartedHonest,
            departed.iter().filter(honest).count() as u64,
        );
        if (0..self.hosts.len()).any(|h| matches!(self.class(h), HostClass::Hostile(_))) {
            let hostile = |h: &&HostIx| matches!(self.class(**h), HostClass::Hostile(_));
            j.int(
                RowInt::ArrivedDishonest,
                arrived.iter().filter(hostile).count() as u64,
            )
            .int(
                RowInt::DepartedDishonest,
                departed.iter().filter(hostile).count() as u64,
            );
        }
        let s = self.joins(swarm, false);
        for (name, v) in [("join", &s.first), ("caught_up", &s.caught_up)] {
            for p in RowInt::P_OF_EVENT_P_P_MS.map(u32::from) {
                if let Some(x) = Joins::at(v, p) {
                    j.int(RowInt::event_p_p_ms(name, p), x);
                }
            }
        }
        j.int(RowInt::JoinUnread, s.n - s.first.len() as u64)
            .int(RowInt::CaughtUpNever, s.n - s.caught_up.len() as u64);
        let losses: Vec<&crate::ParentLoss> = self
            .parent_losses
            .iter()
            .filter(|l| self.class(l.viewer) == HostClass::Honest)
            .collect();
        let mut took: Vec<u64> = losses
            .iter()
            .filter_map(|l| Some(l.noticed_ms?.saturating_sub(l.departed_ms)))
            .collect();
        took.sort_unstable();
        // The push parents are the legacy controller's.
        if self.legacy() {
            j.int(RowInt::ParentLost, losses.len() as u64)
                .int(
                    RowInt::ParentLostStreams,
                    losses.iter().map(|l| l.streams as u64).sum::<u64>(),
                )
                .int(
                    RowInt::ParentLostUnnoticed,
                    (losses.len() - took.len()) as u64,
                );
        }
        for p in RowInt::P_OF_PARENT_LOST_NOTICED_P_P_MS.map(u32::from) {
            if let Some(x) = Joins::at(&took, p) {
                j.int(RowInt::parent_lost_noticed_p_p_ms(p), x);
            }
        }
        if let Some(r) = self.departure_recovery(swarm) {
            j.int(RowInt::DepartStayed, r.stayed as u64)
                .int(RowInt::DepartStranded, r.stranded as u64)
                .int(RowInt::DepartLagPeakMs, u64::from(r.peak_ms))
                .int(RowInt::DepartExcessLagAreaMsS, r.excess_ms_s)
                .int(RowInt::DepartRecoverMs, r.recover_ms)
                .int(RowInt::DepartRecoverCensored, u64::from(r.censored));
        }
    }

    /// With arrivals or departures, their line of the summary: with
    /// departures, how the stayers came through them, and under the legacy
    /// controller, whose push parents they are, the parents lost.
    pub(crate) fn profile_line(&self) -> Option<String> {
        if !self.scenario.profiled() {
            return None;
        }
        let s = self.joins(0, false);
        let q = |v: &[u64]| {
            let at = |p| Joins::at(v, p).map_or("-".to_owned(), |x| x.to_string());
            format!("{}/{}", at(50), at(90))
        };
        let mut line = format!(
            "\n  arrivals {}: {} joins, first frame p50/p90 {} ms, caught up {} ms, {} read nothing, {} never caught up",
            self.scenario.arrivals,
            s.n,
            q(&s.first),
            q(&s.caught_up),
            s.n - s.first.len() as u64,
            s.n - s.caught_up.len() as u64,
        );
        if let (Some(d), Some(r)) = (self.scenario.departures, self.departure_recovery(0)) {
            line.push_str(&format!(
                "\n  departures {d}: {} stayed, {} stranded; lag peak {} ms, {} ms s past {CAUGHT_UP_MS} ms, recovered {} ms after the window opened{}",
                r.stayed,
                r.stranded,
                r.peak_ms,
                r.excess_ms_s,
                r.recover_ms,
                if r.censored { " (not by the stream's end)" } else { "" },
            ));
            if self.legacy() {
                let mut took: Vec<u64> = self
                    .parent_losses
                    .iter()
                    .filter_map(|l| Some(l.noticed_ms?.saturating_sub(l.departed_ms)))
                    .collect();
                took.sort_unstable();
                line.push_str(&format!(
                    "; {} parents lost, noticed p50/p90 {} ms, {} never",
                    self.parent_losses.len(),
                    q(&took),
                    self.parent_losses.len() - took.len(),
                ));
            }
        }
        Some(line)
    }

    /// Viewer `v`'s lag in each second of `swarm`'s stream, in ms: the p99
    /// of the frames it read in the second, or a second more than the last
    /// second's in one it read none in (`None` before its first read), as
    /// `hack/simlab/verdict.py` reads the series.
    pub fn lag_by_second(&self, swarm: usize, v: &ViewerReport) -> Vec<Option<u32>> {
        let Some(spec) = self.scenario.swarms.get(swarm) else {
            return Vec::new();
        };
        let secs = spec.stop.saturating_sub(spec.start).as_secs() as usize;
        let mut by: Vec<Vec<u32>> = vec![Vec::new(); secs];
        for &(seq, lag) in &v.stats.lags {
            let read = self.written_at(swarm, seq) + Duration::from_millis(u64::from(lag));
            if let Some(k) = read.checked_sub(spec.start).map(|d| d.as_secs() as usize)
                && let Some(b) = by.get_mut(k)
            {
                b.push(lag);
            }
        }
        let mut cur: Option<u32> = None;
        by.into_iter()
            .map(|b| {
                cur = match b.is_empty() {
                    false => Some(Percentiles::of(b).p99),
                    true => cur.map(|l| l.saturating_add(1000)),
                };
                cur
            })
            .collect()
    }

    /// With departures ([`crate::Scenario::departures`]), how the viewers
    /// that stayed came through them ([`Recovery`]): `swarm`'s honest
    /// viewers there before the departures' window opened that didn't
    /// leave. Each second's lag is the p90 over them of each one's
    /// ([`Report::lag_by_second`]), from the second the window opens in to
    /// the stream's stop.
    pub fn departure_recovery(&self, swarm: usize) -> Option<Recovery> {
        let d = self.scenario.departures?;
        let spec = self.scenario.swarms.get(swarm)?;
        let open = spec.start + d.at;
        let stayers: Vec<&ViewerReport> = self
            .viewers
            .iter()
            .filter(|v| {
                v.swarm == swarm
                    && self.class(v.host) == HostClass::Honest
                    && self.departure(v.host).is_none()
                    && self.presence(v.host).0 < open
            })
            .collect();
        let per: Vec<Vec<Option<u32>>> = stayers
            .iter()
            .map(|v| self.lag_by_second(swarm, v))
            .collect();
        let secs = spec.stop.saturating_sub(spec.start).as_secs() as usize;
        let k0 = open.saturating_sub(spec.start).as_secs() as usize;
        let target = u32::try_from(CAUGHT_UP_MS).unwrap_or(u32::MAX);
        let (mut excess, mut bad) = (0u64, None);
        for k in k0..secs {
            let mut v: Vec<u32> = per
                .iter()
                .filter_map(|p| p.get(k).copied().flatten())
                .collect();
            v.sort_unstable();
            let Some(q) = sketch::percentile(&v, 90) else {
                continue;
            };
            excess += u64::from(q.saturating_sub(target));
            if q > target {
                bad = Some(k);
            }
        }
        let peak_ms = stayers
            .iter()
            .flat_map(|v| v.stats.lags.iter())
            .filter(|&&(seq, lag)| {
                self.written_at(swarm, seq) + Duration::from_millis(u64::from(lag)) >= open
            })
            .map(|&(_, lag)| lag)
            .max()
            .unwrap_or(0);
        // Whether `h` still had a link to a member of the swarm that was
        // there at its last stats sample.
        let linked = |h: HostIx| {
            self.hosts
                .get(h)
                .and_then(|r| r.neighbours.last())
                .is_some_and(|(_, ns)| {
                    ns.iter()
                        .any(|&n| spec.member(n) && self.departure(n).is_none())
                })
        };
        Some(Recovery {
            stayed: stayers.len(),
            stranded: stayers.iter().filter(|v| !linked(v.host)).count(),
            peak_ms,
            excess_ms_s: excess,
            recover_ms: bad.map_or(0, |k| {
                let end = spec.start + Duration::from_secs(k as u64 + 1);
                end.saturating_sub(open).as_millis() as u64
            }),
            censored: bad.is_some_and(|k| k + 1 == secs),
        })
    }

    /// Swarm `swarm`'s honest viewers (the seed aside) in its two
    /// populations, each classed over the run by its counters summed over
    /// its incarnations: `accepting`, those that accepted a subscription as
    /// a parent at least once ([`SwarmCounters::accepted`]); `delivering`,
    /// those that pushed a chunk to a subscriber at least once
    /// (`pushed_chunks`); and the others, those that never accepted one.
    /// The counters are the legacy controller's: under another, every
    /// population is empty.
    ///
    /// [`SwarmCounters::accepted`]: crate::stats::SwarmCounters::accepted
    pub fn populations(&self, swarm: usize) -> Populations {
        let mut out = Populations::default();
        let Some(spec) = self.scenario.swarms.get(swarm).filter(|_| self.legacy()) else {
            return out;
        };
        for &h in &spec.viewers {
            if h == spec.seed || self.class(h) != HostClass::Honest {
                continue;
            }
            let Some(host) = self.hosts.get(h) else {
                continue;
            };
            let c = host.runner.swarm(swarm);
            if c.accepted > 0 {
                out.accepting.push(h);
            } else {
                out.others.push(h);
            }
            if c.pushed_chunks > 0 {
                out.delivering.push(h);
            }
        }
        out
    }

    /// The swarms' seeds, in host order.
    pub fn seeds(&self) -> Vec<HostIx> {
        let mut seeds: Vec<HostIx> = self.scenario.swarms.iter().map(|s| s.seed).collect();
        seeds.sort_unstable();
        seeds.dedup();
        seeds
    }

    /// The median capacity ÷ cap over `hosts`' samples in each of swarm
    /// `swarm`'s buckets.
    pub fn meter_buckets(&self, swarm: usize, hosts: &[HostIx]) -> Vec<f64> {
        let series: Vec<(Duration, f64, f64)> =
            hosts.iter().flat_map(|&h| self.meter_series(h)).collect();
        self.buckets(swarm)
            .into_iter()
            .map(|(a, b)| {
                let mut v: Vec<f64> = series
                    .iter()
                    .filter(|(t, _, _)| *t >= a && *t < b)
                    .map(|&(_, c, _)| c)
                    .collect();
                deciles(&mut v)[1]
            })
            .collect()
    }

    /// The highest push commitment ÷ cap at any host.
    pub fn peak_committed(&self) -> f64 {
        (0..self.hosts.len())
            .flat_map(|h| self.meter_readings(h))
            .map(|(_, k)| k)
            .fold(0.0, f64::max)
    }

    /// p10/p50/p90 of the meter's queueing delay at `hosts` while a swarm
    /// streams, in milliseconds, over the samples that had one, and the
    /// share of samples that had one.
    pub fn queue_delay_deciles(&self, hosts: &[HostIx]) -> ([f64; 3], f64) {
        let samples: Vec<_> = hosts
            .iter()
            .filter_map(|&h| self.hosts.get(h))
            .flat_map(|h| h.runner.meter.iter())
            .filter(|m| self.live(m.t))
            .collect();
        let mut v: Vec<f64> = samples
            .iter()
            .filter_map(|m| m.queue_delay_ms)
            .map(f64::from)
            .collect();
        let had = if samples.is_empty() {
            0.0
        } else {
            v.len() as f64 / samples.len() as f64
        };
        (deciles(&mut v), had)
    }

    /// p50 of the busy fraction at `hosts` while a swarm streams.
    pub fn busy_median(&self, hosts: &[HostIx]) -> f64 {
        let mut v: Vec<f64> = hosts
            .iter()
            .filter_map(|&h| self.hosts.get(h))
            .flat_map(|h| h.runner.meter.iter())
            .filter(|m| self.live(m.t))
            .map(|m| f64::from(m.busy_permille) / 1000.0)
            .collect();
        deciles(&mut v)[1]
    }

    /// The honest viewers' mean shares of their channels whose peer they
    /// ask for lazy HAVEs, and whose peer asked them of them, over their
    /// meter samples with channels while a swarm streams.
    pub fn lazy_shares(&self) -> [f64; 2] {
        let (mut sum, mut n) = ([0.0; 2], 0u64);
        for m in self
            .honest_viewers()
            .into_iter()
            .filter_map(|h| self.hosts.get(h))
            .flat_map(|h| h.runner.meter.iter())
            .filter(|m| self.live(m.t))
        {
            // The legacy controller's counts alone.
            let (Some(c), Some(out), Some(r#in)) = (m.pace_channels, m.lazy_out, m.lazy_in) else {
                continue;
            };
            if c == 0 {
                continue;
            }
            let c = f64::from(c);
            sum[0] += f64::from(out) / c;
            sum[1] += f64::from(r#in) / c;
            n += 1;
        }
        sum.map(|x| x / n.max(1) as f64)
    }

    /// The share of `hosts`' uplink queue samples while a swarm streams
    /// that wait longer than [`STANDING_QUEUE`]; 0 outside WAN mode.
    pub fn standing_queue(&self, hosts: &[HostIx]) -> f64 {
        let Some(wan) = &self.wan else {
            return 0.0;
        };
        let (mut over, mut n) = (0u64, 0u64);
        for &h in hosts {
            let Some(name) = self.scenario.hosts.get(h).map(|s| s.name.as_str()) else {
                continue;
            };
            let Some(w) = wan.hosts.iter().find(|w| w.name == name) else {
                continue;
            };
            for &(t, wait) in &w.up_queue {
                let Some(t) = t.to_std() else {
                    continue;
                };
                if self.live(t) {
                    n += 1;
                    over += u64::from(wait > STANDING_QUEUE);
                }
            }
        }
        if n == 0 { 0.0 } else { over as f64 / n as f64 }
    }

    /// What `hosts`' own traffic and the competing uploads on their links
    /// each took of what those links could carry over the contended time:
    /// of each host with competing uploads, the time some upload sent
    /// ([`WanHostReport::competing_spans`](crate::WanHostReport::competing_spans))
    /// from the first swarm's start to the last one's stop. Both are link
    /// bytes, the node's as its uplink took them
    /// ([`up_sent`](crate::WanHostReport::up_sent)) and the uploads' at
    /// what the link charges a segment, over the link's capacity
    /// (`report::available` without competing uploads), each summed over
    /// the hosts first: (the node's, the uploads'). `None` where none of
    /// `hosts` had contended time its link could carry anything in.
    pub fn contended_shares(&self, hosts: &[HostIx]) -> Option<[f64; 2]> {
        let wan = self.wan.as_ref()?;
        let from = self.scenario.swarms.iter().map(|s| s.start).min()?;
        let to = self.scenario.swarms.iter().map(|s| s.stop).max()?;
        let (mut node, mut upload, mut capacity) = (0u64, 0u64, 0u64);
        for &h in hosts {
            let Some(spec) = self.scenario.hosts.get(h) else {
                continue;
            };
            let Some(w) = wan.hosts.iter().find(|w| w.name == spec.name) else {
                continue;
            };
            if w.up_sent.is_empty() {
                continue;
            }
            let mut spans: Vec<(Duration, Duration)> = w
                .competing_spans
                .iter()
                .filter_map(|&(a, b)| Some((a.to_std()?.max(from), b.to_std()?.min(to))))
                .filter(|(a, b)| a < b)
                .collect();
            spans.sort_unstable();
            spans.dedup_by(|next, kept| {
                let joins = next.0 <= kept.1;
                if joins {
                    kept.1 = kept.1.max(next.1);
                }
                joins
            });
            for (a, b) in spans {
                let moved = |log: &[(strims_base::time::Duration, u64)]| {
                    competing_before(log, b.into()) - competing_before(log, a.into())
                };
                node += moved(&w.up_sent);
                upload += competing_charge(w.site.profile.framing, moved(&w.competing));
                capacity += available(spec, &[], a, b);
            }
        }
        (capacity > 0).then(|| [node, upload].map(|x| x as f64 / capacity as f64))
    }

    /// A queueing delay reading at `hosts` (`read`, in milliseconds, from
    /// each meter sample) against their uplink queues as `truth` takes
    /// them, over the samples that had a delay while a swarm streamed: the
    /// median absolute error in milliseconds; the share of negatives (see
    /// [`QueueTruth`]) where the delay read at least `threshold_ms` (false
    /// positives); and the share of positives where it read less (false
    /// negatives). `None` outside WAN mode or without samples.
    pub fn queue_delay_accuracy(
        &self,
        hosts: &[HostIx],
        threshold_ms: u32,
        truth: QueueTruth,
        read: impl Fn(&MeterSample) -> Option<u32>,
    ) -> Option<[f64; 3]> {
        let wan = self.wan.as_ref()?;
        let (mut errors, mut neg, mut pos) = (Vec::new(), (0u64, 0u64), (0u64, 0u64));
        for &h in hosts {
            let name = self.scenario.hosts.get(h)?.name.as_str();
            let Some(w) = wan.hosts.iter().find(|w| w.name == name) else {
                continue;
            };
            let queue: Vec<(Duration, u32)> = w
                .up_queue
                .iter()
                .filter_map(|&(t, d)| {
                    Some((
                        t.to_std()?,
                        u32::try_from(d.as_millis().max(0)).unwrap_or(u32::MAX),
                    ))
                })
                .collect();
            for m in self
                .hosts
                .get(h)?
                .runner
                .meter
                .iter()
                .filter(|m| self.live(m.t))
            {
                let Some(delay) = read(m) else {
                    continue;
                };
                let wait = match truth {
                    QueueTruth::Standing => {
                        let from = m.t.saturating_sub(STANDING_WINDOW);
                        queue
                            .iter()
                            .filter(|(t, _)| *t >= from && *t <= m.t)
                            .map(|&(_, d)| d)
                            .min()
                    }
                    QueueTruth::Instant => queue
                        .get(..queue.partition_point(|(t, _)| *t <= m.t))
                        .and_then(<[_]>::last)
                        .map(|&(_, d)| d),
                };
                let Some(wait) = wait else {
                    continue;
                };
                errors.push(f64::from(delay.abs_diff(wait)));
                let negative = match truth {
                    QueueTruth::Standing => wait < SATURATED_STANDING_MS,
                    QueueTruth::Instant => wait < threshold_ms,
                };
                if negative {
                    neg.1 += 1;
                    neg.0 += u64::from(delay >= threshold_ms);
                } else {
                    pos.1 += 1;
                    pos.0 += u64::from(delay < threshold_ms);
                }
            }
        }
        if errors.is_empty() {
            return None;
        }
        let share = |(k, n): (u64, u64)| if n == 0 { 0.0 } else { k as f64 / n as f64 };
        Some([deciles(&mut errors)[1], share(neg), share(pos)])
    }

    /// Bytes per link per second that hosts wrote to measure their paths,
    /// over every host: vnic's frames on the keepalive port, and ppspp's
    /// PING and PONG messages (9 and 17 bytes, before the headers of the
    /// channel payloads they ride in). `None` without link time.
    pub fn path_overhead(&self) -> Option<(f64, f64)> {
        let mut o = crate::stats::PathOverhead::default();
        for h in &self.hosts {
            let p = h.runner.path_overhead;
            o.control_bytes += p.control_bytes;
            o.pings += p.pings;
            o.pongs += p.pongs;
            o.link_ms += p.link_ms;
        }
        if o.link_ms == 0 {
            return None;
        }
        let secs = o.link_ms as f64 / 1000.0;
        Some((
            o.control_bytes as f64 / secs,
            (9 * o.pings + 17 * o.pongs) as f64 / secs,
        ))
    }

    /// Swarm `swarm`'s honest viewers' push subscriptions, summed over
    /// them and their incarnations at the run's end: those they accepted
    /// and rejected as a parent, and those they closed because their
    /// uplink saturated (`PushStats`' accepted, rejected and sheds_sent,
    /// summed).
    pub fn honest_relay_counters(&self, swarm: usize) -> (u64, u64, u64) {
        let Some(spec) = self.scenario.swarms.get(swarm) else {
            return (0, 0, 0);
        };
        let (mut accepted, mut rejected, mut sheds) = (0, 0, 0);
        for &h in &spec.viewers {
            if self.class(h) != HostClass::Honest {
                continue;
            }
            if let Some(host) = self.hosts.get(h) {
                let c = host.runner.swarm(swarm);
                accepted += c.accepted;
                rejected += c.requests_rejected;
                sheds += c.sheds_sent;
            }
        }
        (accepted, rejected, sheds)
    }

    /// The STREAM_REQUESTs swarm `swarm`'s honest viewers (the seed aside)
    /// declined, each counted at the first meter sample after it, from the
    /// viewer's previous sample of the same incarnation (an incarnation's
    /// first sample counts none); and those declined idle, where the bytes
    /// the viewer wrote since that sample, per second, were under half of
    /// what it could upload at the sample ([`Report::upload_cap_at`]: its
    /// uplink's steps and competing uploads in). `(idle, all)`.
    ///
    /// An incarnation's counters start from zero, so a sample whose
    /// declines or bytes written are under the one before is a new
    /// incarnation's first.
    pub fn declined(&self, swarm: usize) -> (u64, u64) {
        let pops = self.populations(swarm);
        let (mut idle, mut all) = (0, 0);
        for &h in pops.accepting.iter().chain(&pops.others) {
            let Some(host) = self.hosts.get(h) else {
                continue;
            };
            for w in host.runner.meter.windows(2) {
                let [a, m] = w else {
                    continue;
                };
                // The legacy controller's counts alone.
                let (Some(was), Some(rejected)) = (a.rejected, m.rejected) else {
                    continue;
                };
                if rejected < was || m.bytes_written < a.bytes_written || m.t <= a.t {
                    continue;
                }
                let d = u64::from(rejected - was);
                all += d;
                let rate = (m.bytes_written - a.bytes_written) as f64 / (m.t - a.t).as_secs_f64();
                let cap = self.upload_cap_at(h, m.asked).unwrap_or(0) as f64;
                if cap > 0.0 && rate < cap / 2.0 {
                    idle += d;
                }
            }
        }
        (idle, all)
    }

    /// The changes of host `h`'s available upload while a swarm streams:
    /// when each came and whether the rate fell. A step of its uplink's
    /// rate is one; a competing upload falls at its start and rises at its
    /// stop, and an outage of its capacity schedule (`report::outages`: a
    /// gap that takes its truth to 0) at the last opportunity before it
    /// and at the first after. Steps and competing uploads that change at
    /// one time count once; an outage's two changes count apart from
    /// anything at their times, so one that ends at the opportunity the
    /// next starts at keeps both.
    pub fn upload_changes(&self, h: HostIx) -> Vec<(Duration, bool)> {
        let Some(spec) = self.scenario.hosts.get(h) else {
            return Vec::new();
        };
        let rate = |t: Duration| {
            spec.up_steps
                .iter()
                .filter(|&&(at, _)| at <= t)
                .max_by_key(|&&(at, _)| at)
                .map(|&(_, r)| r)
        };
        let mut changes: Vec<(Duration, bool)> = spec
            .up_steps
            .iter()
            .filter_map(|&(at, after)| {
                let before = at
                    .checked_sub(Duration::from_nanos(1))
                    .and_then(rate)
                    .or(spec.site.map(|s| s.profile.up))?;
                (after != before).then_some((at, after < before))
            })
            .chain(
                spec.competing
                    .iter()
                    .flat_map(|c| [(c.start, true), (c.stop, false)]),
            )
            .filter(|&(at, _)| self.live(at))
            .collect();
        changes.sort_by_key(|&(at, _)| at);
        changes.dedup_by_key(|&mut (at, _)| at);
        changes.extend(
            crate::report::outages(spec, Duration::ZERO, self.scenario.duration)
                .into_iter()
                .flat_map(|(a, b)| [(a, true), (b, false)])
                .filter(|&(at, _)| self.live(at)),
        );
        changes.sort_by_key(|&(at, _)| at);
        changes
    }

    /// How the meters of `hosts` followed each change of their available
    /// upload, in host and time order.
    pub fn tracking(&self, hosts: &[HostIx]) -> Vec<Tracking> {
        let end = self
            .scenario
            .swarms
            .iter()
            .map(|s| s.stop)
            .max()
            .unwrap_or_default();
        let mut out = Vec::new();
        for &h in hosts {
            let changes = self.upload_changes(h);
            let Some(host) = self.hosts.get(h) else {
                continue;
            };
            for (i, &(at, drop)) in changes.iter().enumerate() {
                let until = changes.get(i + 1).map_or(end, |&(t, _)| t);
                let within: Vec<bool> = host
                    .runner
                    .meter
                    .iter()
                    .filter(|m| m.t >= at && m.t < until)
                    .map(|m| {
                        // Over a link that carries nothing a reading is off
                        // by all of it, and a meter without one hasn't
                        // followed the change, whichever way it went.
                        let cap = self.upload_cap_at(h, m.asked).unwrap_or(0) as f64;
                        cap <= 0.0 || (m.capacity as f64 / cap - 1.0).abs() > TRACK_BAND
                    })
                    .collect();
                if within.is_empty() {
                    continue;
                }
                let off = within.iter().filter(|&&off| off).count();
                out.push(Tracking {
                    host: h,
                    at,
                    drop,
                    off: off as f64 / within.len() as f64,
                });
            }
        }
        out
    }

    /// The lag of the frames swarm `swarm`'s seed wrote in the
    /// [`AFTER_CHANGE`] after each drop of its available upload, and after
    /// each rise.
    pub fn lag_after_changes(&self, swarm: usize) -> (Percentiles, Percentiles) {
        let Some(s) = self.scenario.swarms.get(swarm) else {
            return (Percentiles::default(), Percentiles::default());
        };
        let spans = |drop: bool| -> Vec<(Duration, Duration)> {
            self.upload_changes(s.seed)
                .into_iter()
                .filter(|&(_, d)| d == drop)
                .map(|(at, _)| (at, at + AFTER_CHANGE))
                .collect()
        };
        (
            self.lag_within(swarm, &spans(true)),
            self.lag_within(swarm, &spans(false)),
        )
    }

    /// An adaptive seed's budget changes and copies changes per minute of
    /// stream.
    pub fn seed_changes(&self, swarm: usize) -> (f64, f64) {
        let Some(s) = self.scenario.swarms.get(swarm) else {
            return (0.0, 0.0);
        };
        let Some(host) = self.hosts.get(s.seed) else {
            return (0.0, 0.0);
        };
        let samples: Vec<_> = host
            .runner
            .seed_changes
            .iter()
            .filter(|(t, x, _)| *x == swarm && *t >= s.start && *t <= s.stop)
            .map(|(_, _, seed)| seed)
            .collect();
        let changes = |f: fn(&crate::stats::SeedSample) -> usize| {
            samples
                .iter()
                .zip(samples.iter().skip(1))
                .filter(|(a, b)| f(a) != f(b))
                .count() as f64
        };
        let minutes = (s.stop.saturating_sub(s.start)).as_secs_f64() / 60.0;
        if minutes <= 0.0 {
            return (0.0, 0.0);
        }
        (
            changes(|x| x.budget) / minutes,
            changes(|x| x.copies) / minutes,
        )
    }

    /// With changes of available upload, how the seeds' and swarm 0's
    /// accepting viewers' meters followed them ([`Report::tracking`]) and
    /// the lag after the seed's changes.
    pub(crate) fn tracking_line(&self) -> Option<String> {
        let mut hosts = self.seeds();
        hosts.extend(self.populations(0).accepting);
        let tracking = self.tracking(&hosts);
        if tracking.is_empty() {
            return None;
        }
        let side = |drop: bool| {
            let mut v: Vec<f64> = tracking
                .iter()
                .filter(|x| x.drop == drop)
                .map(|x| x.off)
                .collect();
            let max = v.iter().copied().fold(0.0, f64::max);
            format!("{} {:.2}/{max:.2}", v.len(), deciles(&mut v)[1])
        };
        let (drop, rise) = self.lag_after_changes(0);
        Some(format!(
            "\n  capacity changes: share of meter samples off median/max after drops {}, after rises {}; swarm 0 lag {}s after the seed's drops {drop}, rises {rise}",
            side(true),
            side(false),
            AFTER_CHANGE.as_secs(),
        ))
    }

    /// For streams longer than [`LONG_STREAM`], swarm 0's p99 lag and the
    /// seeds' and its accepting viewers' median capacity ÷ cap per bucket.
    pub(crate) fn bucket_line(&self) -> Option<String> {
        let s = self.scenario.swarms.first()?;
        if s.stop.saturating_sub(s.start) <= LONG_STREAM {
            return None;
        }
        let join = |v: Vec<String>| v.join(" ");
        let mut line = format!(
            "\n  swarm 0 per {} s: p99 ms {}\n    meter seeds {}",
            BUCKET.as_secs(),
            join(
                self.lag_buckets(0)
                    .iter()
                    .map(|p| p.p99.to_string())
                    .collect()
            ),
            join(
                self.meter_buckets(0, &self.seeds())
                    .iter()
                    .map(|c| format!("{c:.2}"))
                    .collect()
            ),
        );
        // The populations are the legacy controller's.
        if self.legacy() {
            line.push_str(&format!(
                "\n    meter accepting {}",
                join(
                    self.meter_buckets(0, &self.populations(0).accepting)
                        .iter()
                        .map(|c| format!("{c:.2}"))
                        .collect()
                ),
            ));
        }
        Some(line)
    }

    /// The hosts' clock offsets counted per [`SkewClass`], in
    /// [`SkewClass::ALL`]'s order, and the largest magnitude.
    pub fn clock_classes(&self) -> ([u64; SkewClass::ALL.len()], strims_base::time::Duration) {
        let mut per = [0; SkewClass::ALL.len()];
        let mut max = strims_base::time::Duration::ZERO;
        for h in &self.hosts {
            if let Some(n) = per.get_mut(SkewClass::of(h.clock_offset) as usize) {
                *n += 1;
            }
            max = max.max(h.clock_offset.abs());
        }
        (per, max)
    }

    /// The run's measures as one JSON object, for scripts: the test, seed,
    /// trace, reads' digest ([`Report::reads_hash`]) and knobs, whether the
    /// test's check passed (`passed`, 0 or 1, and its `failure`, empty when
    /// it passed), its clocks' epoch phase (`epoch_phase_ms`,
    /// [`crate::Scenario::epoch_phase`]), with clock skew its hosts'
    /// offsets (`clock_offsets_ms`, each host's in host order;
    /// `clock_max_ms`, the largest; `clock_<class>`, the hosts per
    /// [`SkewClass::name`]), then per scenario swarm 0 its viewers of each
    /// hostile kind (`free_riders`, `liars`, `whitewashers`, `hogs`,
    /// `grabbers`, `withholders`, `colluders`, `echo_free_riders`,
    /// `echo_liars`: `hostile.rs`), its stream count (`streams`, at least
    /// 1), delivery, lag (overall and per bucket), its
    /// viewers' playback at each delay `D` of [`DELAYS_MS`]
    /// (`stalls_per_min_D`, `stalled_share_D`, `startup_ms_D`: [`Totals`]
    /// of their playouts, and with hostile hosts the honest viewers' with
    /// `_honest`), the meter's measures, and the relays, whole-copy holders
    /// and seed's answers (`relay_share`, `holder_short`,
    /// `seed_pull_share`; see the module docs). With a utilization margin,
    /// its factor (`margin`, [`crate::Scenario::margin`]). With
    /// arrivals or departures: their profiles (`arrivals`, `depart`), the viewers that arrived and
    /// departed (`arrived`, `departed`, each with `_honest`), the joins
    /// ([`Report::joins`]: `join_p50_ms`, `join_p90_ms`, `join_unread`,
    /// `caught_up_p50_ms`, `caught_up_p90_ms`, `caught_up_never`), the
    /// push parents lost to departures (`parent_lost`,
    /// `parent_lost_streams`, and how soon they were noticed:
    /// `parent_lost_noticed_p50_ms`, `parent_lost_noticed_p90_ms`,
    /// `parent_lost_unnoticed`) and, with departures, the stayers' recovery
    /// ([`Report::departure_recovery`]: `depart_stayed`, `depart_stranded`,
    /// `depart_lag_peak_ms`, `depart_excess_lag_area_ms_s`,
    /// `depart_recover_ms`, `depart_recover_censored`).
    pub fn row(&self, test: &str, failure: Option<&str>) -> String {
        let reads = self.reads_hash();
        // The fields of the legacy controller's counters are left out
        // under another controller.
        let legacy = self.legacy();
        let mut j = JsonRow::default();
        j.str(RowText::Test, test)
            .str(RowText::Scenario, &self.scenario.name)
            .int(RowInt::Seed, self.seed)
            .str(
                RowText::Trace,
                self.trace_hash.get(..16).unwrap_or_default(),
            )
            .str(RowText::ReadsHash, reads.get(..16).unwrap_or_default())
            .int(RowInt::Passed, u64::from(failure.is_none()))
            .str(RowText::Failure, failure.unwrap_or_default())
            .int(
                RowInt::SendBufferMs,
                self.scenario
                    .send_buffer
                    .map_or(0, |b| b.uplink_queue.as_millis() as u64),
            )
            .int(
                RowInt::KnownUplink,
                u64::from(
                    self.scenario
                        .hosts
                        .iter()
                        .any(|h| h.upload_capacity.is_some() || h.upload_capacity_live),
                ),
            )
            .str(RowText::ClockSkew, &self.scenario.clock_skew.to_string())
            .int(
                RowInt::EpochPhaseMs,
                self.scenario
                    .epoch_phase
                    .map_or(0, |p| p.as_millis() as u64),
            );
        if !self.scenario.clock_skew.is_off() {
            let (per, max) = self.clock_classes();
            let offsets = self.hosts.iter().map(|h| h.clock_offset.as_millis());
            j.ints(RowInts::ClockOffsetsMs, offsets)
                .int(RowInt::ClockMaxMs, max.as_millis().unsigned_abs());
            for (c, n) in SkewClass::ALL.into_iter().zip(per) {
                j.int(RowInt::clock_class(c.name()), n);
            }
        }
        let swarm = 0;
        if !self.scenario.arrivals.is_t0() {
            j.str(RowText::Arrivals, &self.scenario.arrivals.to_string());
        }
        if let Some(d) = self.scenario.departures {
            j.str(RowText::Depart, &d.to_string());
        }
        if let Some(m) = self.scenario.margin {
            j.num(RowNum::Margin, m);
        }
        let viewers = self
            .scenario
            .swarms
            .get(swarm)
            .map_or(&[][..], |s| &s.viewers);
        for &kind in crate::hostile::KINDS {
            if let Some(field) = crate::hostile::count_field(kind) {
                let n = viewers
                    .iter()
                    .filter(|&&v| self.class(v) == HostClass::Hostile(kind))
                    .count();
                j.int(field, n as u64);
            }
        }
        let lag = self.lag(swarm);
        let buckets = self.lag_buckets(swarm);
        let streams = self
            .scenario
            .swarms
            .get(swarm)
            .map_or(1, |s| s.options.stream_count.max(1));
        if let Some(ms) = self.live_window_ms(swarm) {
            j.int(RowInt::LiveWindowMs, ms);
        }
        j.int(RowInt::Streams, streams as u64)
            .num(RowNum::Delivery, self.delivery(swarm))
            .int(RowInt::LagP50Ms, u64::from(lag.p50))
            .int(RowInt::LagP99Ms, u64::from(lag.p99))
            .ints(
                RowInts::BucketP50Ms,
                buckets.iter().map(|p| u64::from(p.p50)),
            )
            .ints(
                RowInts::BucketP99Ms,
                buckets.iter().map(|p| u64::from(p.p99)),
            );
        self.playback_cols(swarm, &mut j);
        let seeds = self.seeds();
        j.int(RowInt::n_role("seeds"), seeds.len() as u64);
        let pops = self.populations(swarm);
        let pop_list = [
            ("accepting", &pops.accepting),
            ("delivering", &pops.delivering),
        ];
        for (name, hosts) in pop_list.into_iter().chain([("others", &pops.others)]) {
            let mut v = self.window_readings(swarm, hosts);
            v.sort_by(f64::total_cmp);
            for p in RowNum::P_OF_METER_POP_P_P {
                if let Some(x) = percentile(&v, p) {
                    j.num(RowNum::meter_pop_p_p(name, p), x);
                }
            }
            if legacy {
                j.int(RowInt::n_pop(name), hosts.len() as u64).nums(
                    RowNums::meter_bucket_pop(name),
                    self.meter_buckets(swarm, hosts),
                );
            }
        }
        let (mut capacity, mut budget) = self.seed_meter(swarm);
        capacity.sort_by(f64::total_cmp);
        budget.sort_by(f64::total_cmp);
        for p in RowNum::P_OF_METER_SEED_P_P {
            if let Some(x) = percentile(&capacity, p) {
                j.num(RowNum::meter_seed_p_p(p), x);
            }
        }
        for p in RowNum::P_OF_METER_BUDGET_SEED_P_P {
            if let Some(x) = percentile(&budget, p) {
                j.num(RowNum::meter_budget_seed_p_p(p), x);
            }
        }
        if let Some((share, mut over)) = self.seed_outages(swarm) {
            j.num(RowNum::MeterSeedOutageShare, share);
            over.sort_unstable();
            for p in RowInt::P_OF_METER_SEED_OUTAGE_OVER_BPS_P_P {
                if let Some(x) = sketch::percentile(&over, u32::from(p)) {
                    j.int(RowInt::meter_seed_outage_over_bps_p_p(p), x);
                }
            }
        }
        // Under another controller than the legacy one, the seeds' meter
        // fields want its samples: one that doesn't push takes none.
        let metered = seeds
            .iter()
            .filter_map(|&h| self.hosts.get(h))
            .any(|h| !h.runner.meter.is_empty());
        if legacy || metered {
            j.nums(RowNums::MeterBucketSeeds, self.meter_buckets(swarm, &seeds));
            let (qd, had) = self.queue_delay_deciles(&seeds);
            j.nums(RowNums::QueueDelaySeedsMs, qd)
                .num(RowNum::QueueDelaySeedsHad, had)
                .num(RowNum::BusySeedsP50, self.busy_median(&seeds));
        }
        j.num(RowNum::StandingSeeds, self.standing_queue(&seeds));
        if legacy {
            for (name, hosts) in pop_list {
                j.num(RowNum::standing_pop(name), self.standing_queue(hosts));
            }
            let [lazy_out, lazy_in] = self.lazy_shares();
            j.num(RowNum::PeakCommitted, self.peak_committed())
                .num(RowNum::HaveLazyOutShare, lazy_out)
                .num(RowNum::HaveLazyInShare, lazy_in);
        }
        type Reading = fn(&MeterSample) -> Option<u32>;
        let readings: [(&str, QueueTruth, Reading); 5] = [
            ("qd", QueueTruth::Standing, |m| m.queue_delay_ms),
            ("qdv", QueueTruth::Standing, |m| m.path_delay_ms),
            ("qdb", QueueTruth::Standing, |m| m.path_queued_ms),
            ("qdbi", QueueTruth::Instant, |m| m.path_queued_ms),
            ("qdl", QueueTruth::Instant, |m| m.path_latest_ms),
        ];
        for (reading, truth, read) in readings {
            for (name, hosts) in [("seeds", &seeds), pop_list[0], pop_list[1]] {
                if let Some([err, fp, fneg]) =
                    self.queue_delay_accuracy(hosts, QUEUE_DELAY_THRESHOLD_MS, truth, read)
                {
                    j.num(RowNum::reading_err_role_ms(reading, name), err)
                        .num(RowNum::reading_fp_role(reading, name), fp)
                        .num(RowNum::reading_fn_role(reading, name), fneg);
                }
            }
        }
        let others: Vec<HostIx> = (0..self.scenario.hosts.len())
            .filter(|h| !seeds.contains(h))
            .collect();
        for (role, hosts) in [("seeds", &seeds), ("others", &others)] {
            if let Some([node, upload]) = self.contended_shares(hosts) {
                j.num(RowNum::contended_share_side_role("node", role), node)
                    .num(RowNum::contended_share_side_role("upload", role), upload);
            }
        }
        if legacy {
            let (idle, declined) = self.declined(swarm);
            j.int(RowInt::Declined, declined)
                .int(RowInt::DeclinedIdle, idle);
            let (accepted, rejected, sheds) = self.honest_relay_counters(swarm);
            j.int(RowInt::RelayAccepted, accepted)
                .int(RowInt::RelayRejected, rejected)
                .int(RowInt::ShedsSent, sheds);
        }
        if let Some((control, pings)) = self.path_overhead() {
            j.num(RowNum::ControlBpsLink, control)
                .num(RowNum::PingBpsLink, pings);
        }
        let mut tracked = false;
        for (role, hosts) in [("seeds", &seeds), pop_list[0], pop_list[1]] {
            let tracking = self.tracking(hosts);
            if tracking.is_empty() {
                continue;
            }
            tracked = true;
            for (name, drop) in [("drop", true), ("rise", false)] {
                let mut v: Vec<f64> = tracking
                    .iter()
                    .filter(|x| x.drop == drop)
                    .map(|x| x.off)
                    .collect();
                let n = v.len() as u64;
                // A direction without changes has no reading: the deciles
                // of none read 0, a meter that tracked every change.
                if n > 0 {
                    let max = v.iter().copied().fold(0.0, f64::max);
                    j.nums(
                        RowNums::meter_off_change_role(name, role),
                        [deciles(&mut v)[1], max],
                    );
                }
                j.int(RowInt::meter_off_change_n_role(name, role), n);
            }
        }
        if tracked {
            let (drop, rise) = self.lag_after_changes(swarm);
            j.int(RowInt::SeedDropLagP99Ms, u64::from(drop.p99))
                .int(RowInt::SeedRiseLagP99Ms, u64::from(rise.p99));
        }
        if legacy {
            let (budget, copies) = self.seed_changes(swarm);
            j.num(RowNum::SeedBudgetChangesPerMin, budget)
                .num(RowNum::SeedCopiesChangesPerMin, copies);
        }
        if let Some(seed) = self
            .scenario
            .swarms
            .get(swarm)
            .and_then(|s| self.hosts.get(s.seed))
            .and_then(|h| h.runner.seeds.get(&swarm))
        {
            j.int(RowInt::SeedFirstWave, seed.first_wave as u64)
                .int(RowInt::SeedFirstWaveCapacity, seed.first_wave_capacity)
                .int(RowInt::SeedBudget, seed.budget as u64)
                .int(RowInt::SeedCopies, seed.copies as u64);
        }
        // The seed's answers queued, refused and dropped, and how long its
        // pushes and answers waited in its runner's queues.
        if let Some(r) = self
            .scenario
            .swarms
            .get(swarm)
            .and_then(|s| self.hosts.get(s.seed))
            .map(|h| &h.runner)
            .filter(|_| legacy)
        {
            let c = r.swarm(swarm);
            j.int(RowInt::SeedAnswersQueued, c.answers_queued)
                .int(RowInt::SeedAnswersRefused, c.answers_refused)
                .int(RowInt::SeedAnswersDropped, c.answers_dropped);
            if let Some(w) = r.waits.get(&swarm) {
                for (name, h) in [("push", &w[0]), ("answer", &w[1])] {
                    for p in RowInt::P_OF_SEED_QUEUE_WAIT_P_P_MS {
                        if let Some(d) = sketch::wait_percentile(h, p.into()) {
                            j.int(
                                RowInt::seed_queue_wait_p_p_ms(name, p),
                                d.as_millis().max(0) as u64,
                            );
                        }
                    }
                }
            }
        }
        // The viewers' uplink use: bytes written to sockets over the run
        // against their uplink for the stream's span (with arrivals or
        // departures, the span each was there for).
        if let Some(spec) = self.scenario.swarms.get(swarm) {
            let secs = spec.stop.saturating_sub(spec.start).as_secs_f64().max(1e-9);
            let profiled = self.scenario.profiled();
            let mut util: Vec<f64> = spec
                .viewers
                .iter()
                .chain(&spec.relays)
                .filter_map(|&h| {
                    let cap = self.upload_cap(h)? as f64;
                    let secs = match profiled {
                        true => self.streamed(h).as_secs_f64().max(1e-9),
                        false => secs,
                    };
                    Some(self.hosts.get(h)?.uploaded as f64 / (cap * secs))
                })
                .collect();
            util.sort_by(f64::total_cmp);
            for p in RowNum::P_OF_VIEWER_UTIL_P_P {
                if let Some(u) = percentile(&util, p) {
                    j.num(RowNum::viewer_util_p_p(p), u);
                }
            }
            // Relays' fan-out: push subscribers per transfer sample of a
            // viewer with any.
            let mut fanout: Vec<usize> = spec
                .viewers
                .iter()
                .chain(&spec.relays)
                .filter_map(|&h| self.hosts.get(h))
                .flat_map(|r| {
                    r.transfers
                        .iter()
                        .filter(|(_, s, _)| *s == swarm)
                        .filter_map(|(_, _, x)| x.children.filter(|&c| c > 0))
                })
                .collect();
            fanout.sort_unstable();
            for p in RowInt::P_OF_FANOUT_P_P {
                if let Some(f) = sketch::percentile(&fanout, p.into()) {
                    j.int(RowInt::fanout_p_p(p), f as u64);
                }
            }
            if let Some(x) = self.relay_share(swarm) {
                j.num(RowNum::RelayShare, x);
            }
            if let Some(x) = self.holder_short(swarm) {
                j.num(RowNum::HolderShort, x);
            }
            if let Some(d) = self.depths(swarm) {
                for (name, v) in d {
                    j.num(name, v);
                }
            }
            // Parent changes (prunes and switches) per viewer-minute (with
            // arrivals or departures, per minute each viewer was there).
            let c = self.swarm_counters(swarm);
            let viewers = spec.viewers.len().max(1) as f64;
            let minutes = match profiled {
                true => {
                    let ms: u128 = spec
                        .viewers
                        .iter()
                        .map(|&h| self.streamed(h).as_millis())
                        .sum();
                    (ms as f64 / 60_000.0).max(1e-9)
                }
                false => viewers * secs / 60.0,
            };
            if legacy {
                j.num(
                    RowNum::ParentChangesPerMin,
                    (c.pruned + c.switched) as f64 / minutes,
                );
            }
        }
        let c = self.swarm_counters(swarm);
        // Requests timed out ([`Report::timeouts`]): the honest viewers',
        // the seed's, and with hostile hosts theirs (`_dishonest`) below.
        let (timeouts, seed_timeouts, hostile_timeouts) = self.timeouts(swarm);
        let (chunks_read, wasted) = self.chunk_reads(swarm);
        if let Some(x) = self.seed_pull_share(swarm) {
            j.num(RowNum::SeedPullShare, x);
        }
        j.num(RowNum::SeedChunkShare, self.data_share(swarm))
            .num(RowNum::SeedUploadShare, self.uploads(swarm).seed_share);
        if legacy {
            j.num(RowNum::Duplicates, self.duplicates(swarm))
                .int(RowInt::PushHits, c.hits)
                .int(RowInt::PushMisses, c.misses)
                .int(RowInt::Pruned, c.pruned)
                .int(RowInt::Shed, c.shed)
                .int(RowInt::Switched, c.switched)
                .int(RowInt::TimeoutsHonest, timeouts);
        }
        j.int(RowInt::ChunksRead, chunks_read);
        if legacy {
            j.int(RowInt::Wasted, wasted)
                .int(RowInt::SeedTimeouts, seed_timeouts);
        }
        j.num(RowNum::SimSecs, self.sim_secs)
            .num(RowNum::WallSecs, self.wall_secs);
        self.window_cols(swarm, &mut j);
        let [links_p50, links_p90] = self.link_counts();
        let [formed, dropped] = self.link_churn();
        let [eclipsed, cut] = self.eclipse();
        let hostile: Vec<HostIx> = (0..self.hosts.len())
            .filter(|&h| matches!(self.class(h), HostClass::Hostile(_)))
            .collect();
        // The honest viewers' lag and delivery, and with hostile hosts
        // theirs (`_dishonest`).
        let honest = self.honest_viewers();
        let s = self
            .scenario
            .swarms
            .first()
            .map_or(Duration::ZERO, |s| s.start);
        let e = self
            .scenario
            .swarms
            .first()
            .map_or(Duration::ZERO, |s| s.stop);
        let pops = [("honest", &honest), ("dishonest", &hostile)];
        for (name, hosts) in pops.iter().take(1 + usize::from(!hostile.is_empty())) {
            let lag = self.lag_of_between(swarm, hosts, s, e);
            j.int(RowInt::lag_p99_ms_who(name), u64::from(lag.p99))
                .int(RowInt::lag_p50_ms_who(name), u64::from(lag.p50))
                .num(RowNum::delivery_who(name), self.delivery_of(swarm, hosts));
        }
        if legacy && !hostile.is_empty() {
            j.int(RowInt::TimeoutsDishonest, hostile_timeouts);
        }
        let stripes = self.stripe_lags(swarm);
        for (key, p) in [(RowInt::StripeP90Ms, 90), (RowInt::StripeP99Ms, 99)] {
            if let Some(x) = sketch::percentile(&stripes, p) {
                j.int(key, u64::from(x));
            }
        }
        if let Some(worst) = self.region_lags(swarm).values().map(|p| p.p99).max() {
            j.int(RowInt::WorstRegionP99Ms, u64::from(worst));
        }
        if let Some((delivery, lag)) = self.cross() {
            j.num(RowNum::CrossDelivery, delivery)
                .int(RowInt::CrossP50Ms, u64::from(lag.p50))
                .int(RowInt::CrossP99Ms, u64::from(lag.p99));
        }
        j.int(RowInt::LinksP50, links_p50)
            .int(RowInt::LinksP90, links_p90)
            .num(RowNum::LinksFormedPerHostMin, formed)
            .num(RowNum::LinksDroppedPerHostMin, dropped)
            .num(RowNum::EclipsedShare, eclipsed)
            .num(RowNum::CutFromSeedShare, cut);
        for (key, v) in self.capacity_position(swarm) {
            j.num(key, v);
        }
        let viewers = self.honest_viewers();
        let (trials, wins) = viewers
            .iter()
            .filter_map(|&h| self.hosts.get(h))
            .fold((0, 0), |(t, w), r| {
                (t + r.pool_trials, w + r.pool_trial_wins)
            });
        let minutes = self.viewer_minutes(&viewers);
        if trials > 0 && minutes > 0.0 {
            j.num(RowNum::PoolTrialsPerHostMin, trials as f64 / minutes)
                .num(RowNum::PoolTrialWins, wins as f64 / trials as f64);
        }
        // A seed's first wave of offers, and when its viewers found it
        // (`pool-find`).
        if let Some(r) = self
            .scenario
            .swarms
            .get(swarm)
            .and_then(|s| self.hosts.get(s.seed))
        {
            j.int(RowInt::SeedOffers30s, r.offers_early);
        }
        let mut resolved: Vec<u64> = viewers
            .iter()
            .filter_map(|&h| {
                let at = self.hosts.get(h)?.source_resolved_ms?;
                Some(at.saturating_sub(self.presence(h).0.as_millis() as u64))
            })
            .collect();
        resolved.sort_unstable();
        if let Some(p90) = sketch::percentile(&resolved, 90) {
            j.int(RowInt::SourceResolvedP90Ms, p90);
        }
        let r = self.joins(swarm, true);
        if r.n > 0 {
            for (name, v) in [("first", &r.first), ("caught_up", &r.caught_up)] {
                for p in RowInt::P_OF_REJOIN_EVENT_P_P_MS.map(u32::from) {
                    if let Some(x) = Joins::at(v, p) {
                        j.int(RowInt::rejoin_event_p_p_ms(name, p), x);
                    }
                }
            }
            j.int(RowInt::RejoinUnread, r.n - r.first.len() as u64)
                .int(RowInt::RejoinCaughtUpNever, r.n - r.caught_up.len() as u64);
        }
        if self.scenario.profiled() {
            self.audience_cols(swarm, &mut j);
        }
        for (key, outcome) in EXCHANGE_COLS {
            j.int(key, self.exchanges_ended(outcome));
        }
        self.media_cols(swarm, &mut j);
        self.ledger_cols(&mut j);
        self.ack_cols(&mut j);
        self.seed_alloc_cols(swarm, &mut j);
        self.loop_cols(&mut j);
        j.finish()
    }

    /// With the window model, the acknowledgements the seed's TCP
    /// receivers sent, of what its viewers sent it, and the honest
    /// viewers' (summed), of what reached them, by why
    /// ([`crate::ACK_WHYS`]: `seed_ack_now`, `viewer_ack_timer`, ...),
    /// pure ones and those data carried alike; and the mean and p90 of the
    /// delayed ones' waits (`*_delack_mean_ms`, `*_delack_p90_ms`, to the
    /// millisecond below), from the first byte owed to the timer's send.
    fn ack_cols(&self, j: &mut JsonRow) {
        let Some(wan) = &self.wan else {
            return;
        };
        if !wan.hosts.iter().any(|w| w.ack_whys.iter().any(|&n| n > 0)) {
            return;
        }
        let seeds = self.seeds();
        let (mut seed, mut viewer) = (
            ([0u64; crate::ACK_WHYS.len()], crate::AckWaits::default()),
            ([0u64; crate::ACK_WHYS.len()], crate::AckWaits::default()),
        );
        for (i, h) in self.hosts.iter().enumerate() {
            let Some(w) = wan.hosts.iter().find(|x| x.name == h.name) else {
                continue;
            };
            let into = if seeds.contains(&i) {
                &mut seed
            } else if self.class(i) == HostClass::Honest {
                &mut viewer
            } else {
                continue;
            };
            for (a, b) in into.0.iter_mut().zip(w.ack_whys) {
                *a += b;
            }
            into.1.merge(&w.ack_waits);
        }
        for (role, (whys, waits)) in [("seed", seed), ("viewer", viewer)] {
            for (why, n) in crate::ACK_WHYS.iter().zip(whys) {
                j.int(RowInt::role_ack_why(role, why), n);
            }
            if let (Some(mean), Some(p90)) = (waits.mean_ms(), waits.percentile_ms(90)) {
                j.num(RowNum::role_delack_mean_ms(role), mean)
                    .int(RowInt::role_delack_p90_ms(role), p90);
            }
        }
    }

    /// The uplinks' bytes by layer over every host (`up_*`, adding up to
    /// `up_wire`): the ppspp layers from
    /// the honest hosts' runners; `up_hostile`, what hostile hosts wrote;
    /// `up_ports`, vnic's other ports (vpn, rpc); `up_vnic`, vnic's frame
    /// headers, control frames and link handshakes; and in WAN mode
    /// `up_transport`, the transports' framing and resends, and `up_acks`,
    /// pure ACKs and SACKs alone. Then the waste in the honest viewers'
    /// inbound data, the wire bytes per byte of the stream they read, each
    /// population's overhead per second over its uplink
    /// ([`Report::populations`]), the seed's wire bytes over what it wrote,
    /// the packets (WAN mode; acknowledgements count as small) and vnic's
    /// frames.
    fn ledger_cols(&self, j: &mut JsonRow) {
        let secs = self.sim_secs.max(1e-9);
        let wan = |h: &HostReport| {
            self.wan
                .as_ref()
                .and_then(|w| w.hosts.iter().find(|x| x.name == h.name))
        };
        let hostile = |h: HostIx| matches!(self.class(h), HostClass::Hostile(_));
        let (mut up, mut down) = (ChannelMetrics::default(), ChannelMetrics::default());
        let (mut ports, mut vnic, mut transport, mut acks, mut hostile_bytes) = (0, 0, 0, 0, 0);
        let (mut wire_down, mut packets, mut small, mut frames, mut frame_bytes) = (0, 0, 0, 0, 0);
        let mut ack_packets = 0;
        let seeds = self.seeds();
        // A host's bytes through its uplink, framing included, and its
        // packets.
        let wire = |h: &HostReport| {
            let w = wan(h);
            let framing = w.map_or(0, |w| {
                w.stats.up_bytes.saturating_sub(w.app_bytes) + w.ack_bytes
            });
            (h.uploaded + framing, w.map(|w| w.stats.up_packets + w.acks))
        };
        for (i, h) in self.hosts.iter().enumerate() {
            if hostile(i) {
                hostile_bytes += h.uploaded;
            } else {
                let sent = h.ppspp.outbound.wire_bytes();
                up.merge(&h.ppspp.outbound);
                ports += h.frame_bytes.saturating_sub(sent);
                vnic += h.uploaded.saturating_sub(h.frame_bytes.max(sent));
                frames += h.frames_written;
                frame_bytes += h.frame_bytes;
                if !seeds.contains(&i) {
                    down.merge(&h.ppspp.inbound);
                }
            }
            match wan(h) {
                Some(w) => {
                    transport += w.stats.up_bytes.saturating_sub(w.app_bytes);
                    acks += w.ack_bytes;
                    wire_down += w.stats.down_bytes;
                    packets += w.stats.up_packets + w.acks;
                    small += w.stats.small_packets + w.acks;
                    ack_packets += w.acks;
                }
                None => wire_down += h.downloaded,
            }
        }
        let useful: u64 = self
            .viewers
            .iter()
            .filter(|v| !hostile(v.host))
            .map(|v| {
                let media = self.media.get(v.swarm).is_some_and(Option::is_some);
                let size = match media {
                    true => self
                        .scenario
                        .swarms
                        .get(v.swarm)
                        .map_or(0, |s| s.options.chunk_size),
                    false => crate::stream::FRAME_LEN,
                };
                v.stats.received.len() * size as u64
            })
            .sum();
        let up_wire = up.wire_bytes() + ports + vnic + hostile_bytes + transport + acks;
        let waste = down
            .data_bytes
            .saturating_sub(down.new_bytes + down.stale_bytes + down.invalid_bytes);
        j.int(RowInt::UpPayload, up.data_bytes)
            .int(RowInt::UpDataHdr, up.data_header_bytes)
            .int(RowInt::UpIntegrity, up.integrity_bytes)
            .int(RowInt::UpSigned, up.signed_integrity_bytes)
            .int(RowInt::UpHave, up.have_bytes)
            .int(RowInt::UpAck, up.ack_bytes)
            .int(RowInt::UpRequest, up.request_bytes)
            .int(RowInt::UpPing, up.ping_bytes)
            .int(RowInt::UpStream, up.stream_bytes)
            .int(RowInt::UpAnnounce, up.announce_bytes)
            .int(RowInt::UpSession, up.session_bytes)
            .int(RowInt::UpPushRead, up.push_read_bytes)
            .int(RowInt::UpChanHdr, up.header_bytes)
            .int(RowInt::UpHostile, hostile_bytes)
            .int(RowInt::UpVnic, vnic)
            .int(RowInt::UpPorts, ports)
            .int(RowInt::UpTransport, transport)
            .int(RowInt::UpAcks, acks)
            .int(RowInt::UpWire, up_wire)
            .int(RowInt::DownWire, wire_down)
            .int(RowInt::DupBytes, waste)
            .int(RowInt::StaleBytes, down.stale_bytes)
            .int(RowInt::UsefulBytes, useful)
            .num(RowNum::WirePerUseful, up_wire as f64 / useful.max(1) as f64);

        let share = |i: HostIx| {
            let h = self.hosts.get(i)?;
            let over = wire(h).0.saturating_sub(h.ppspp.outbound.data_bytes);
            Some(over as f64 / (self.upload_cap(i)? as f64 * secs))
        };
        let shares = |hosts: &[HostIx]| {
            let mut v: Vec<f64> = hosts
                .iter()
                .filter(|&&h| self.class(h) == HostClass::Honest)
                .filter_map(|&h| share(h))
                .collect();
            v.sort_by(f64::total_cmp);
            v
        };
        let at = |v: &[f64], p: u8| percentile(v, p);
        let seed = self.scenario.swarms.first().map(|s| s.seed);
        if let Some(x) = seed.and_then(share) {
            j.num(RowNum::OvhSeed, x);
        }
        if let Some(h) = seed.and_then(|s| self.hosts.get(s)) {
            j.num(
                RowNum::SeedWirePerWritten,
                wire(h).0 as f64 / h.uploaded.max(1) as f64,
            );
        }
        let pops = self.populations(0);
        for (name, hosts) in [
            ("accepting", &pops.accepting),
            ("delivering", &pops.delivering),
            ("others", &pops.others),
        ] {
            let v = shares(hosts);
            for p in RowNum::P_OF_OVH_POP_P_P {
                if let Some(x) = at(&v, p) {
                    j.num(RowNum::ovh_pop_p_p(name, p), x);
                }
            }
        }
        if self.wan.is_some() {
            let mut pps: Vec<f64> = (0..self.hosts.len())
                .filter(|h| !seeds.contains(h))
                .filter(|&h| self.class(h) == HostClass::Honest)
                .filter_map(|h| wire(self.hosts.get(h)?).1)
                .map(|p| p as f64 / secs)
                .collect();
            pps.sort_by(f64::total_cmp);
            j.int(RowInt::PacketsUp, packets)
                .int(RowInt::PacketsAck, ack_packets)
                .num(
                    RowNum::SmallPacketShare,
                    small as f64 / packets.max(1) as f64,
                );
            for (name, p) in [(RowNum::PpsP50, 50), (RowNum::PpsP90, 90)] {
                if let Some(x) = at(&pps, p) {
                    j.num(name, x);
                }
            }
            if let Some(p) = seed.and_then(|s| wire(self.hosts.get(s)?).1) {
                j.num(RowNum::SeedPps, p as f64 / secs);
            }
        }
        j.num(
            RowNum::FrameBytesMean,
            frame_bytes as f64 / frames.max(1) as f64,
        )
        .num(
            RowNum::MsgsPerPayload,
            up.messages() as f64 / up.payloads.max(1) as f64,
        );
    }

    /// Swarm `swarm`'s live window in ms of its stream: the time a node's
    /// store ring spans, its bytes (its window's chunks times their size,
    /// the node's defaults filling what the scenario leaves unset, as
    /// `Swarm::new` fills them) over the bytes a second its writer fills
    /// it with; `None` without the swarm or a fill. A media swarm's writer
    /// moves the ring a whole unit (`MediaLog::unit_chunks` chunks) at each
    /// signing, early or full: an early unit's chunks past its data are
    /// data-less (`strims_ppspp::Writer::flush`) but hold their places in
    /// the ring, so a stream signed early fills it faster than it sends
    /// data ([`Report::swarm_rate`]); its fill is its units' chunks over
    /// its seconds. A frame swarm's writer signs full units alone, so its
    /// fill is its stream's rate ([`crate::spec::SwarmSpec::rate`]). A peer sends a
    /// chunk only while its store holds it, and a viewer reads one only
    /// while its own does, so a viewer that gets its chunks as they leave
    /// its senders' windows reads them about two windows late: what bounds
    /// the lag a starved viewer's frames read at.
    pub(crate) fn live_window_ms(&self, swarm: usize) -> Option<u64> {
        let s = self.scenario.swarms.get(swarm)?;
        let o = s
            .options
            .clone()
            .assign_defaults(&strims_ppspp::SwarmOptions::default_options());
        let fill = match self.media.get(swarm).and_then(Option::as_ref) {
            Some(m) => {
                let bytes = m.units as f64 * m.unit_chunks as f64 * m.chunk as f64;
                bytes / s.stop.saturating_sub(s.start).as_secs_f64().max(1e-9)
            }
            None => s.rate(),
        };
        let bytes = (o.live_window as f64) * (o.chunk_size as f64);
        (fill > 0.0).then(|| (bytes * 1e3 / fill).round() as u64)
    }

    /// The request windows of the honest hosts' open channels of `swarm`
    /// at every stats sample while it streamed ([`WindowSamples`]): the
    /// window's p10, p50 and p90 and the
    /// flight's p50 and p90 in KiB, the requests out's p50, p90 and most,
    /// and the queuing delay's and the request timeout's p50 and p90 in
    /// ms. Most samples of a push channel have nothing out, so the flight
    /// and the requests out also read over the samples with any
    /// (`*_busy_*`), with the share of samples with requests out
    /// (`reqs_out_share`). Then in WAN mode the honest hosts' uplink
    /// queues' waits over their samples while a swarm streams, in ms
    /// (`upq_ms_*`: p50, p90 and the longest). Columns without samples are
    /// left out.
    fn window_cols(&self, swarm: usize, j: &mut JsonRow) {
        let honest = |i: HostIx| self.class(i) == HostClass::Honest;
        let mut w = WindowSamples::default();
        for (i, h) in self.hosts.iter().enumerate() {
            if honest(i)
                && let Some(x) = h.runner.windows.get(&swarm)
            {
                w.merge(x);
            }
        }
        let (flight, requests) = (w.flight.nonzero(), w.requests_out.nonzero());
        for (name, h, unit, ps) in [
            ("cwnd_kib", &w.cwnd, 1024.0, &[10, 50, 90][..]),
            ("flight_kib", &w.flight, 1024.0, &[50, 90]),
            ("flight_kib_busy", &flight, 1024.0, &[50, 90]),
            ("reqs_out", &w.requests_out, 1.0, &[50, 90]),
            ("reqs_out_busy", &requests, 1.0, &[50, 90]),
            ("ledbat_qd_ms", &w.queuing_delay, 1e3, &[50, 90]),
            ("cto_ms", &w.cto, 1e3, &[50, 90]),
        ] {
            for &p in ps {
                if let Some(x) = h.percentile(p) {
                    j.num(RowNum::window_p_p(name, p), x as f64 / unit);
                }
            }
        }
        if let Some(n) = w.requests_out.max() {
            j.int(RowInt::ReqsOutMax, n).num(
                RowNum::ReqsOutShare,
                requests.count() as f64 / w.requests_out.count() as f64,
            );
        }
        let Some(wan) = &self.wan else {
            return;
        };
        let mut waits: Vec<i64> = Vec::new();
        for (i, spec) in self.scenario.hosts.iter().enumerate() {
            if !honest(i) {
                continue;
            }
            let Some(up) = wan.hosts.iter().find(|x| x.name == spec.name) else {
                continue;
            };
            waits.extend(
                up.up_queue
                    .iter()
                    .filter(|(t, _)| t.to_std().is_some_and(|t| self.live(t)))
                    .map(|(_, d)| d.as_micros().max(0)),
            );
        }
        waits.sort_unstable();
        // Read through the sketch in the unit written, milliseconds.
        for p in RowNum::P_OF_UPQ_MS_P_P {
            if let Some(&x) = sketch::nth(&waits, p.into()) {
                j.num(RowNum::upq_ms_p_p(p), sketch::floor_f64(x as f64 / 1e3));
            }
        }
        if let Some(&x) = waits.last() {
            j.num(RowNum::UpqMsMax, x as f64 / 1e3);
        }
    }

    /// A digest (SHA-256, in hex) of the honest viewers' reads: each
    /// viewer's swarm, host and frames read, then each frame's seq and lag,
    /// which with its write time ([`Report::written_at`]) is when it was
    /// read. The trace records the run's events and few of its reads, so a
    /// change that moves only readers (where one starts, what it skips) can
    /// keep the trace and changes this.
    pub fn reads_hash(&self) -> String {
        let mut h = Sha256::new();
        let honest = self
            .viewers
            .iter()
            .filter(|v| self.class(v.host) == HostClass::Honest);
        for v in honest {
            h.update((v.swarm as u64).to_be_bytes());
            h.update((v.host as u64).to_be_bytes());
            h.update((v.stats.lags.len() as u64).to_be_bytes());
            for &(seq, lag) in &v.stats.lags {
                h.update(seq.to_be_bytes());
                h.update(lag.to_be_bytes());
            }
        }
        hex::encode(h.finalize())
    }

    /// Every swarm's viewers that are honest, each once.
    pub fn honest_viewers(&self) -> Vec<HostIx> {
        let mut v: Vec<HostIx> = self
            .scenario
            .swarms
            .iter()
            .flat_map(|s| s.viewers.iter().copied())
            .filter(|&h| self.class(h) == HostClass::Honest)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Of the transfer samples of `swarm`'s honest viewers in its steady
    /// window ([`Report::seed_meter_window`]), the share at which the
    /// viewer had at least one push subscriber: the row's `relay_share`.
    /// `None` without any (no transfer samples with the legacy controller's
    /// push stats, or no window).
    pub fn relay_share(&self, swarm: usize) -> Option<f64> {
        let (from, to) = self.seed_meter_window(swarm)?;
        let (mut relays, mut samples) = (0u64, 0u64);
        for h in self.honest_in(swarm) {
            for (_, _, x) in self.transfers_between(h, swarm, from, to) {
                let Some(children) = x.children else {
                    continue;
                };
                samples += 1;
                relays += u64::from(children > 0);
            }
        }
        (samples > 0).then(|| relays as f64 / samples as f64)
    }

    /// Of the intervals between consecutive transfer samples of `swarm`'s
    /// honest viewers in its steady window ([`Report::seed_meter_window`])
    /// at both of which the viewer held a whole copy from the seed (the
    /// seed every stream's open parent), the share in which its on-time
    /// pushes met under `HOLDER_WHOLE` of the push deadlines that came due
    /// in it (the changes in its `hits` and `misses`): the row's
    /// `holder_short`. Each chunk it is owed resolves once, as a hit or a
    /// miss, so where the samples fall moves chunks between intervals but
    /// not an interval's share of them, which a count of the chunks
    /// published would have it cut through the bursts its pushes come in.
    /// An interval with no deadline due, its counters fallen (its scheduler
    /// restarted) or longer than two stats periods (its host was down) is
    /// left out; `None` without any.
    pub fn holder_short(&self, swarm: usize) -> Option<f64> {
        let intervals = self.holder_intervals(swarm)?;
        let short = intervals
            .iter()
            .filter(|&&(hits, due)| (hits as f64) < HOLDER_WHOLE * due as f64)
            .count();
        Some(short as f64 / intervals.len() as f64)
    }

    /// The median over [`Report::holder_short`]'s intervals of each one's
    /// hits over the push deadlines due in it: the row's `holder_copy`.
    /// `None` without an interval.
    pub fn holder_copy(&self, swarm: usize) -> Option<f64> {
        let mut shares: Vec<f64> = self
            .holder_intervals(swarm)?
            .iter()
            .map(|&(hits, due)| hits as f64 / due as f64)
            .collect();
        shares.sort_by(f64::total_cmp);
        percentile(&shares, 50)
    }

    /// [`Report::holder_short`]'s intervals, each its hits and the push
    /// deadlines due in it, in viewer and time order; `None` without one.
    fn holder_intervals(&self, swarm: usize) -> Option<Vec<(u64, u64)>> {
        let spec = self.scenario.swarms.get(swarm)?;
        let (from, to) = self.seed_meter_window(swarm)?;
        let streams = spec.options.stream_count.max(1);
        let gap = self
            .scenario
            .stats_every
            .unwrap_or(Duration::from_secs(1))
            .saturating_mul(2);
        let whole = |x: &TransferSample| {
            x.parent_peers
                .as_ref()
                .is_some_and(|p| p.len() == streams && p.iter().all(|&p| p == Some(spec.seed)))
        };
        let mut shares = Vec::new();
        for h in self.honest_in(swarm) {
            let samples: Vec<_> = self.transfers_between(h, swarm, from, to).collect();
            for w in samples.windows(2) {
                let [(ta, _, a), (tb, _, b)] = w else {
                    continue;
                };
                // The legacy controller's push counters.
                let (Some(ah), Some(am), Some(bh), Some(bm)) = (a.hits, a.misses, b.hits, b.misses)
                else {
                    continue;
                };
                let dt = tb.saturating_sub(*ta);
                let fell = bh < ah || bm < am;
                if dt.is_zero() || dt > gap || fell || !whole(a) || !whole(b) {
                    continue;
                }
                let hits = bh.saturating_sub(ah);
                let due = hits + bm.saturating_sub(am);
                if due == 0 {
                    continue;
                }
                shares.push((hits, due));
            }
        }
        (!shares.is_empty()).then_some(shares)
    }

    /// Of the chunks `swarm`'s seed sent over its incarnations, the share
    /// that answered requests (sent less pushed, over sent): the row's
    /// `seed_pull_share`. `None` when it sent none.
    pub fn seed_pull_share(&self, swarm: usize) -> Option<f64> {
        let s = self.scenario.swarms.get(swarm)?;
        let c = self.hosts.get(s.seed)?.runner.swarm(swarm);
        (c.chunks_sent > 0)
            .then(|| c.chunks_sent.saturating_sub(c.pushed_chunks) as f64 / c.chunks_sent as f64)
    }

    /// `swarm`'s viewers that are honest.
    fn honest_in(&self, swarm: usize) -> Vec<HostIx> {
        self.scenario.swarms.get(swarm).map_or(Vec::new(), |s| {
            s.viewers
                .iter()
                .copied()
                .filter(|&h| self.class(h) == HostClass::Honest)
                .collect()
        })
    }

    /// Host `h`'s transfer samples of `swarm` from `from` to `to` of run
    /// time, in order.
    fn transfers_between(
        &self,
        h: HostIx,
        swarm: usize,
        from: Duration,
        to: Duration,
    ) -> impl Iterator<Item = &(Duration, usize, TransferSample)> {
        self.hosts
            .get(h)
            .into_iter()
            .flat_map(|r| r.transfers.iter())
            .filter(move |(t, s, _)| *s == swarm && *t >= from && *t <= to)
    }

    fn class(&self, h: HostIx) -> HostClass {
        self.scenario
            .hosts
            .get(h)
            .map_or(HostClass::Infra, |s| s.class)
    }

    /// Swarm `swarm`'s honest viewers' transport chunks: those they read
    /// ([`ViewerStats::read`]), and those they received but already had
    /// (`SwarmCounters::wasted_chunks`, every incarnation).
    ///
    /// [`ViewerStats::read`]: crate::stream::ViewerStats::read
    pub fn chunk_reads(&self, swarm: usize) -> (u64, u64) {
        let honest = || {
            self.viewers
                .iter()
                .filter(move |v| v.swarm == swarm && self.class(v.host) == HostClass::Honest)
        };
        let read = honest().map(|v| v.stats.chunks_read).sum();
        let wasted = honest()
            .filter_map(|v| self.hosts.get(v.host))
            .map(|r| r.runner.swarm(swarm).wasted_chunks)
            .sum();
        (read, wasted)
    }

    /// The requests of swarm `swarm` that timed out unanswered
    /// ([`crate::stats::SwarmCounters::timeouts`], every incarnation): the
    /// honest viewers' (every host but
    /// the seed and the hostile ones), the seed's, and the hostile hosts'.
    pub fn timeouts(&self, swarm: usize) -> (u64, u64, u64) {
        let seed = self.scenario.swarms.get(swarm).map(|s| s.seed);
        let (mut honest, mut seeds, mut hostile) = (0, 0, 0);
        for (h, r) in self.hosts.iter().enumerate() {
            let t = r.runner.swarm(swarm).timeouts;
            if Some(h) == seed {
                seeds += t;
            } else if matches!(self.class(h), HostClass::Hostile(_)) {
                hostile += t;
            } else {
                honest += t;
            }
        }
        (honest, seeds, hostile)
    }

    /// p50 and p90 of the honest viewers' link counts over their stats
    /// samples from [`NET_WARM`] after their arrival on, while they were
    /// there ([`Report::presence`]).
    pub fn link_counts(&self) -> [u64; 2] {
        let mut v: Vec<u64> = self
            .honest_viewers()
            .into_iter()
            .filter_map(|h| Some((h, self.hosts.get(h)?)))
            .flat_map(|(h, r)| r.neighbours.iter().map(move |x| (h, x)))
            .filter(|&(h, (t, _))| *t >= NET_WARM && self.there(h, *t, NET_WARM))
            .map(|(_, (_, ns))| ns.len() as u64)
            .collect();
        v.sort_unstable();
        [50, 90].map(|p| sketch::percentile(&v, p).unwrap_or(0))
    }

    /// Links the honest viewers made and lost, per minute of run they were
    /// there for ([`Report::viewer_minutes`]).
    pub fn link_churn(&self) -> [f64; 2] {
        let viewers = self.honest_viewers();
        let minutes = self.viewer_minutes(&viewers);
        let (mut added, mut removed) = (0, 0);
        for r in viewers.iter().filter_map(|&h| self.hosts.get(h)) {
            added += r.peers_added;
            removed += r.peers_removed;
        }
        if minutes <= 0.0 {
            return [0.0; 2];
        }
        [added as f64 / minutes, removed as f64 / minutes]
    }

    /// Over the honest viewers' stats samples from [`NET_WARM`] after their
    /// arrival on, while they were there ([`Report::presence`]), in rounds
    /// of a second: the share with no honest neighbour, and the share with
    /// no path to their swarm's seed through honest hosts. A link counts in
    /// a round when either end reported it.
    pub fn eclipse(&self) -> [f64; 2] {
        let n = self.hosts.len();
        let honest: Vec<bool> = (0..n).map(|h| self.class(h) == HostClass::Honest).collect();
        let rounds = self.link_rounds();
        let viewers: Vec<(HostIx, HostIx)> = self
            .scenario
            .swarms
            .iter()
            .flat_map(|s| s.viewers.iter().map(move |&v| (v, s.seed)))
            .filter(|&(v, _)| honest.get(v).copied().unwrap_or(false))
            .collect();
        let (mut samples, mut eclipsed, mut cut) = (0u64, 0u64, 0u64);
        for (&sec, g) in &rounds {
            let mut reach: BTreeMap<HostIx, Vec<bool>> = BTreeMap::new();
            for &(v, seed) in &viewers {
                let Some(ns) = g.get(v) else {
                    continue;
                };
                if ns.is_empty() || !self.there(v, Duration::from_secs(sec), NET_WARM) {
                    continue;
                }
                samples += 1;
                let honest_of = |x: &HostIx| honest.get(*x).copied().unwrap_or(false);
                if !ns.iter().any(honest_of) {
                    eclipsed += 1;
                }
                let r = reach
                    .entry(seed)
                    .or_insert_with(|| honest_reach(g, &honest, seed));
                if !r.get(v).copied().unwrap_or(false) {
                    cut += 1;
                }
            }
        }
        if samples == 0 {
            return [0.0; 2];
        }
        let s = samples as f64;
        [eclipsed as f64 / s, cut as f64 / s]
    }

    /// The link graph in rounds of a second from [`NET_WARM`] on: each
    /// host's neighbours, a link counting when either end reported it.
    fn link_rounds(&self) -> BTreeMap<u64, Vec<Vec<HostIx>>> {
        let n = self.hosts.len();
        let mut rounds: BTreeMap<u64, Vec<Vec<HostIx>>> = BTreeMap::new();
        for (h, r) in self.hosts.iter().enumerate() {
            for (t, ns) in &r.neighbours {
                if *t < NET_WARM {
                    continue;
                }
                let g = rounds
                    .entry(t.as_secs())
                    .or_insert_with(|| vec![Vec::new(); n]);
                for &x in ns {
                    if let Some(e) = g.get_mut(h) {
                        e.push(x);
                    }
                    if let Some(e) = g.get_mut(x) {
                        e.push(h);
                    }
                }
            }
        }
        rounds
    }

    /// Where the honest viewers of `swarm` sit by their uplinks (`Report::upload_cap`),
    /// as ROW columns; none while their uplinks are alike (three distinct
    /// at least):
    /// - `cap_depth_rho`: Spearman's rank correlation of the uplink with
    ///   the mean push-tree depth (a stream's hops to the seed), and
    ///   `cap_depth_rho_startup` over the first [`BUCKET`]: negative while
    ///   strong uplinks sit near the seed;
    /// - `cap_fanout_rho`: with the mean children;
    /// - `cap_hops_rho`: with the mean hops to the seed in the link graph
    ///   (through hosts other than infrastructure);
    /// - `seed_nbr_up_p50` and `depth1_up_p50`: the median uplink of the
    ///   seed's neighbours, and of the viewers it pushes to, each second's
    ///   median over the run;
    /// - `top_seed_link_s`: when the strongest viewer first neighbours the
    ///   seed, seconds after the stream's start or its arrival, whichever
    ///   came last (the stream's length if never);
    /// - `lag_p99_ms_weak`: the lag p99 of the weakest quarter;
    /// - `seed_offers_per_min`: offers to link the seed answered and
    ///   refused, per minute of run.
    pub(crate) fn capacity_position(&self, swarm: usize) -> Vec<(RowNum, f64)> {
        let mut out = Vec::new();
        let Some(spec) = self.scenario.swarms.get(swarm) else {
            return out;
        };
        let up: BTreeMap<HostIx, f64> = self
            .honest_viewers()
            .into_iter()
            .filter(|h| spec.viewers.contains(h))
            .filter_map(|h| Some((h, self.upload_cap(h)? as f64)))
            .collect();
        let mut distinct: Vec<f64> = up.values().copied().collect();
        distinct.sort_by(f64::total_cmp);
        distinct.dedup();
        if distinct.len() < 3 {
            return out;
        }
        let median = |mut v: Vec<f64>| -> Option<f64> {
            v.sort_by(f64::total_cmp);
            percentile(&v, 50)
        };
        let rho = |means: &BTreeMap<HostIx, (f64, u64)>| {
            let pairs: Vec<(f64, f64)> = means
                .iter()
                .filter_map(|(h, &(sum, n))| Some((*up.get(h)?, sum / n.max(1) as f64)))
                .collect();
            spearman(&pairs)
        };
        if let Some(walk) = self.depth_walk(swarm) {
            let mean_depth = |to: Duration| {
                let mut m: BTreeMap<HostIx, (f64, u64)> = BTreeMap::new();
                for &(t, v, k) in &walk {
                    if t < to && (1..=7).contains(&k) {
                        let e = m.entry(v).or_default();
                        e.0 += k as f64;
                        e.1 += 1;
                    }
                }
                m
            };
            if let Some(r) = rho(&mean_depth(spec.stop)) {
                out.push((RowNum::CapDepthRho, r));
            }
            if let Some(r) = rho(&mean_depth(spec.start + BUCKET)) {
                out.push((RowNum::CapDepthRhoStartup, r));
            }
            let mut by_second: BTreeMap<Duration, Vec<f64>> = BTreeMap::new();
            for &(t, v, k) in &walk {
                if k == 1
                    && let Some(&u) = up.get(&v)
                {
                    by_second.entry(t).or_default().push(u);
                }
            }
            for v in by_second.values_mut() {
                v.dedup();
            }
            if let Some(m) = median(by_second.into_values().filter_map(median).collect()) {
                out.push((RowNum::Depth1UpP50, m));
            }
        }
        let mut children: BTreeMap<HostIx, (f64, u64)> = BTreeMap::new();
        for &h in up.keys() {
            for (t, s, x) in self.hosts.get(h).map_or(&[][..], |r| &r.transfers[..]) {
                if *s == swarm
                    && *t >= spec.start + DEPTH_WARM
                    && let Some(c) = x.children
                {
                    let e = children.entry(h).or_default();
                    e.0 += c as f64;
                    e.1 += 1;
                }
            }
        }
        if let Some(r) = rho(&children) {
            out.push((RowNum::CapFanoutRho, r));
        }
        let rounds = self.link_rounds();
        let infra: Vec<bool> = (0..self.hosts.len())
            .map(|h| self.class(h) == HostClass::Infra)
            .collect();
        let mut hops: BTreeMap<HostIx, (f64, u64)> = BTreeMap::new();
        let mut seed_nbrs = Vec::new();
        let top = up
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0)))
            .map(|(&h, _)| h);
        let mut top_linked: Option<u64> = None;
        for (&t, g) in &rounds {
            let ns = g.get(spec.seed).map_or(&[][..], Vec::as_slice);
            if top.is_some_and(|x| ns.contains(&x)) && top_linked.is_none() {
                top_linked = Some(t);
            }
            if let Some(m) = median(ns.iter().filter_map(|x| up.get(x).copied()).collect()) {
                seed_nbrs.push(m);
            }
            let mut dist = vec![u64::MAX; g.len()];
            let mut queue = std::collections::VecDeque::from([spec.seed]);
            if let Some(d) = dist.get_mut(spec.seed) {
                *d = 0;
            }
            while let Some(x) = queue.pop_front() {
                let dx = dist.get(x).copied().unwrap_or(u64::MAX);
                for &y in g.get(x).map_or(&[][..], Vec::as_slice) {
                    if infra.get(y).copied().unwrap_or(true) {
                        continue;
                    }
                    if let Some(d) = dist.get_mut(y)
                        && *d == u64::MAX
                    {
                        *d = dx + 1;
                        queue.push_back(y);
                    }
                }
            }
            for &h in up.keys() {
                if let Some(&d) = dist.get(h)
                    && d != u64::MAX
                {
                    let e = hops.entry(h).or_default();
                    e.0 += d as f64;
                    e.1 += 1;
                }
            }
        }
        if let Some(r) = rho(&hops) {
            out.push((RowNum::CapHopsRho, r));
        }
        if let Some(m) = median(seed_nbrs) {
            out.push((RowNum::SeedNbrUpP50, m));
        }
        let length = spec.stop.saturating_sub(spec.start).as_secs_f64();
        let came = top.map_or(spec.start, |h| self.presence(h).0.max(spec.start));
        let linked = top_linked.map_or(length, |t| {
            (t as f64 - came.as_secs_f64()).clamp(0.0, length)
        });
        out.push((RowNum::TopSeedLinkS, linked));
        let mut by_up: Vec<(f64, HostIx)> = up.iter().map(|(&h, &u)| (u, h)).collect();
        by_up.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let weak: Vec<HostIx> = by_up
            .iter()
            .take(by_up.len().div_ceil(4))
            .map(|&(_, h)| h)
            .collect();
        let lag = self.lag_of_between(swarm, &weak, spec.start, spec.stop);
        out.push((RowNum::LagP99MsWeak, f64::from(lag.p99)));
        let minutes = self.scenario.duration.as_secs_f64() / 60.0;
        if let Some(r) = self.hosts.get(spec.seed)
            && minutes > 0.0
        {
            let answered = r.exchange_outcomes.get("Answered").copied().unwrap_or(0);
            out.push((
                RowNum::SeedOffersPerMin,
                (answered + r.offers_refused) as f64 / minutes,
            ));
        }
        out
    }

    /// The honest viewers' peer exchanges that ended so.
    pub fn exchanges_ended(&self, outcome: &str) -> u64 {
        self.honest_viewers()
            .into_iter()
            .filter_map(|h| self.hosts.get(h))
            .filter_map(|r| r.exchange_outcomes.get(outcome))
            .sum()
    }

    /// Each viewer's push-tree depth per stream, once a second from
    /// [`DEPTH_WARM`] after the stream's start (and its arrival) while it
    /// was there, from the transfer samples (each host's latest by then): `(second,
    /// viewer, k)`, `k` the hops to the seed (1-6), 7 deeper, 0 no parent,
    /// 8 a cycle, 9 a chain that ends at a viewer with no parent (or one
    /// that departed). `None` without transfer samples with the legacy
    /// controller's parents.
    fn depth_walk(&self, swarm: usize) -> Option<Vec<(Duration, HostIx, usize)>> {
        let spec = self.scenario.swarms.get(swarm)?;
        let hosts: Vec<HostIx> = spec.viewers.iter().chain(&spec.relays).copied().collect();
        let mut samples: Vec<(Duration, HostIx, &[Option<usize>])> = hosts
            .iter()
            .filter_map(|&h| self.hosts.get(h).map(|r| (h, r)))
            .flat_map(|(h, r)| {
                r.transfers
                    .iter()
                    .filter(|(_, s, _)| *s == swarm)
                    .filter_map(move |(t, _, x)| Some((*t, h, x.parent_peers.as_deref()?)))
            })
            .collect();
        if samples.is_empty() {
            return None;
        }
        samples.sort_by_key(|&(t, h, _)| (t, h));
        let streams = samples.iter().map(|s| s.2.len()).max().unwrap_or(0);
        let mut latest: BTreeMap<HostIx, &[Option<usize>]> = BTreeMap::new();
        let mut out = Vec::new();
        let from = spec.start + DEPTH_WARM;
        let mut next = from;
        let mut it = samples.iter().peekable();
        // A host that departed parents no one from then on.
        let left: Vec<Option<Duration>> = (0..self.hosts.len())
            .map(|h| self.departure(h).map(|(at, _)| at))
            .collect();
        let gone = |x: usize, t: Duration| left.get(x).copied().flatten().is_some_and(|at| at <= t);
        while let Some(&&(t, h, p)) = it.peek() {
            if t >= next {
                // A second's snapshot: every viewer's chain per stream,
                // from its own DEPTH_WARM after its arrival.
                for &v in &hosts {
                    let Some(pv) = latest.get(&v) else { continue };
                    if !self.there(v, next, DEPTH_WARM) {
                        continue;
                    }
                    for st in 0..streams {
                        let parent = |x: usize| {
                            latest
                                .get(&x)
                                .filter(|_| !gone(x, next))
                                .and_then(|p| p.get(st).copied().flatten())
                        };
                        let mut at = pv.get(st).copied().flatten();
                        let mut seen = vec![v];
                        let k = loop {
                            match at {
                                None if seen.len() == 1 => break 0,
                                None => break 9,
                                Some(x) if x == spec.seed && seen.len() <= 6 => break seen.len(),
                                Some(x) if x == spec.seed => break 7,
                                Some(x) if seen.contains(&x) => break 8,
                                Some(x) => {
                                    seen.push(x);
                                    at = parent(x);
                                }
                            }
                        };
                        out.push((next, v, k));
                    }
                }
                next = t.max(next) + Duration::from_secs(1);
                continue;
            }
            latest.insert(h, p);
            it.next();
        }
        Some(out)
    }

    /// The push trees' depth over the viewers' (viewer, stream) pairs,
    /// once a second from `DEPTH_WARM` after the stream's start, from the
    /// transfer samples (each host's latest by then): the shares with no
    /// open parent, `h` hops from the seed (1 to 6), deeper, in a cycle,
    /// and in a chain that ends at a viewer with no open parent. `None`
    /// without transfer samples.
    pub(crate) fn depths(&self, swarm: usize) -> Option<Vec<(RowNum, f64)>> {
        let walk = self.depth_walk(swarm)?;
        let mut counts = [0u64; 10];
        for &(_, _, k) in &walk {
            if let Some(c) = counts.get_mut(k) {
                *c += 1;
            }
        }
        let all = counts.iter().sum::<u64>();
        if all == 0 {
            return None;
        }
        let names = [
            RowNum::DepthNone,
            RowNum::depth_hops("1"),
            RowNum::depth_hops("2"),
            RowNum::depth_hops("3"),
            RowNum::depth_hops("4"),
            RowNum::depth_hops("5"),
            RowNum::depth_hops("6"),
            RowNum::DepthDeeper,
            RowNum::DepthCycle,
            RowNum::DepthPullRooted,
        ];
        Some(
            names
                .into_iter()
                .zip(counts)
                .map(|(n, c)| (n, c as f64 / all as f64))
                .collect(),
        )
    }

    /// Swarm `swarm`'s run second by second, for the tables
    /// ([`Report::write_tables`]); `None` without transfer samples
    /// ([`Scenario::transfer_samples`]). Second `k` is `[k, k + 1)` s after
    /// the stream's start, through the run's end. Its fields, the
    /// per-second ones by second:
    ///
    /// | field | |
    /// |---|---|
    /// | `rate`, `chunk`, `frame` | the stream's bytes per second, chunk and frame sizes |
    /// | `secs` | the stream's length in seconds; the seconds after it are the run's tail |
    /// | `seed_up` | `[s, bytes per second]`: the seed's uplink from the start and at each step, `s` from the stream's start |
    /// | `viewer_up` | the viewers' uplinks, summed |
    /// | `lag`, `frames` | per viewer, the p99 lag in ms of the frames it read in each second (-1 without any) and how many it read; with arrivals or departures, `frames` is -1 in a second it wasn't there in ([`Report::presence`]) |
    /// | `missed` | per viewer, the frames written in each second it was owed ([`Report::owed`]) and never read; -1 where `frames` is |
    /// | `present` | the honest viewers' transfer samples in the second: the honest viewers there while the stats tick once a second, more with a finer [`Scenario::stats_every`] (each viewer once per tick) |
    /// | `hits`, `misses`, `pruned` | over the viewers, pushes before their deadline, deadlines released to pull, and parents pruned; -1 under another controller than the legacy one, whose counters they are, as `parents`, `copies`, `sent` and `pushed` are |
    /// | `parents` | the viewers' median count of streams with an open parent |
    /// | `capacity`, `busy`, `avail` | the seed's meter at its last reading of the second, the stats tick that closes it (the one the second's counters come from): `capacity` the seed's meter's (`UplinkReadings::capacity`), `busy` in thousandths; and the uplink it had at the second's middle |
    /// | `copies` | the adaptive seed's copies at the second's middle (as of the tick that opens it) |
    /// | `sent`, `pushed` | chunks the seed sent, and of them pushes |
    /// | `seed_ovh`, `viewer_ovh` | bytes the seed and the honest viewers (summed) wrote to their links that weren't chunk data ([`crate::TransferSample::overhead`]; the row's `up_transport` and `up_acks` have the transports') |
    /// | `budget_capacity` | the capacity reading an adaptive seed's latest allocation check measured its budget from, at `capacity`'s reading (`PushStats::seed_budget_capacity`: of the busy time's meter its own, bounded by what the seed wrote lately, and once its window was cut by `SEED_GROWTH`; of the uplink meter `capacity`'s at the check; 0 until measured, -1 without a reading or for another seed) |
    /// | `written`, `chunks` | a media swarm's chunks published: those holding media, then with those of padding alone |
    ///
    /// [`Scenario::transfer_samples`]: crate::Scenario::transfer_samples
    /// [`Scenario::stats_every`]: crate::Scenario::stats_every
    pub(crate) fn series_data(&self, swarm: usize) -> Option<SeriesData> {
        let spec = self.scenario.swarms.get(swarm)?;
        let viewers: Vec<_> = self.viewers.iter().filter(|v| v.swarm == swarm).collect();
        let sampled = |h: HostIx| {
            self.hosts.get(h).map_or(Vec::new(), |r| {
                r.transfers
                    .iter()
                    .filter(|(t, s, _)| *s == swarm && *t > spec.start)
                    .map(|(t, _, x)| (*t, x))
                    .collect::<Vec<_>>()
            })
        };
        if viewers.iter().all(|v| sampled(v.host).is_empty()) {
            return None;
        }
        let start = spec.start;
        let n = self.scenario.duration.saturating_sub(start).as_secs() as usize;
        let second = |t: Duration| -> Option<usize> {
            let k = (t.checked_sub(start)?.as_millis() / 1000) as usize;
            (k < n).then_some(k)
        };
        // A transfer sample counts what happened in the second before its
        // tick; a pass over the nodes takes a few ms, so a tick's samples
        // land just after it.
        let sample_second = |t: Duration| {
            let k = (t.checked_sub(start)?.as_millis() + 500) / 1000;
            (k >= 1 && (k as usize) <= n).then(|| k as usize - 1)
        };
        let mut lags = Vec::new();
        let mut frames = Vec::new();
        let mut missed = Vec::new();
        for v in &viewers {
            let mut by: Vec<Vec<u32>> = vec![Vec::new(); n];
            for &(seq, lag) in &v.stats.lags {
                let written = self.written_at(swarm, seq);
                if let Some(k) = second(written + Duration::from_millis(u64::from(lag)))
                    && let Some(b) = by.get_mut(k)
                {
                    b.push(lag);
                }
            }
            // The seconds the viewer was there for (with arrivals or
            // departures); `frames` is -1 in the others.
            let (arrive, leave) = self.presence(v.host);
            let there = |k: usize| {
                let a = start + Duration::from_secs(k as u64);
                !self.scenario.profiled() || (a + Duration::from_secs(1) > arrive && a < leave)
            };
            lags.push(
                by.iter()
                    .map(|b| {
                        if b.is_empty() {
                            -1
                        } else {
                            i64::from(Percentiles::of(b.iter().copied()).p99)
                        }
                    })
                    .collect::<Vec<_>>(),
            );
            frames.push(
                by.iter()
                    .enumerate()
                    .map(|(k, b)| if there(k) { b.len() as i64 } else { -1 })
                    .collect::<Vec<_>>(),
            );
            let owed = self.owed(v);
            let written = self.written.get(swarm);
            missed.push(
                (0..n)
                    .map(|k| {
                        if !there(k) {
                            return -1;
                        }
                        let a = start + Duration::from_secs(k as u64);
                        let w = self.frames_between(swarm, a, a + Duration::from_secs(1));
                        let w = w.start.max(owed.start)..w.end.min(owed.end);
                        written.map_or(0, |s| s.missing_from(&v.stats.received, w)) as i64
                    })
                    .collect::<Vec<_>>(),
            );
        }
        // Counters restart from 0 with a restarted node.
        let delta = |now: u64, before: u64| if now >= before { now - before } else { now };
        // The legacy controller's counters, which a sample under another
        // controller lacks: read as 0 here, their columns written -1 below.
        let n0 = |x: Option<u64>| x.unwrap_or(0);
        let (mut hits, mut misses, mut pruned, mut present) =
            (vec![0; n], vec![0; n], vec![0; n], vec![0; n]);
        let mut parents: Vec<Vec<i64>> = vec![Vec::new(); n];
        let mut viewer_ovh = vec![0; n];
        // The push counters are the honest viewers'.
        for v in viewers
            .iter()
            .filter(|v| !matches!(self.class(v.host), HostClass::Hostile(_)))
        {
            let mut last: Option<&crate::TransferSample> = None;
            for (t, x) in sampled(v.host) {
                if let Some(k) = sample_second(t) {
                    let (h, m, p, o) = last.map_or((0, 0, 0, 0), |l| {
                        (n0(l.hits), n0(l.misses), n0(l.pruned), l.overhead)
                    });
                    if let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = (
                        hits.get_mut(k),
                        misses.get_mut(k),
                        pruned.get_mut(k),
                        present.get_mut(k),
                        parents.get_mut(k),
                        viewer_ovh.get_mut(k),
                    ) {
                        *a += delta(n0(x.hits), h) as i64;
                        *b += delta(n0(x.misses), m) as i64;
                        *c += delta(n0(x.pruned), p) as i64;
                        *d += 1;
                        if let Some(n) = x.parents {
                            e.push(n as i64);
                        }
                        *f += delta(x.overhead, o) as i64;
                    }
                }
                last = Some(x);
            }
        }
        let parents: Vec<i64> = parents
            .iter_mut()
            .map(|p| {
                p.sort_unstable();
                sketch::percentile(p, 50).unwrap_or(-1)
            })
            .collect();
        let seed = spec.seed;
        let (mut sent, mut pushed, mut seed_ovh) = (vec![0; n], vec![0; n], vec![0; n]);
        let mut last: Option<&crate::TransferSample> = None;
        for (t, x) in sampled(seed) {
            if let Some(k) = sample_second(t)
                && let (Some(a), Some(b), Some(o)) =
                    (sent.get_mut(k), pushed.get_mut(k), seed_ovh.get_mut(k))
            {
                let (c, p, v) = last.map_or((0, 0, 0), |l| {
                    (n0(l.chunks_sent), n0(l.pushed_chunks), l.overhead)
                });
                *a += delta(n0(x.chunks_sent), c) as i64;
                *b += delta(n0(x.pushed_chunks), p) as i64;
                *o += delta(x.overhead, v) as i64;
            }
            last = Some(x);
        }
        let (mut capacity, mut busy) = (vec![-1; n], vec![-1; n]);
        let mut budget_capacity = vec![-1; n];
        if let Some(h) = self.hosts.get(seed) {
            for m in &h.runner.meter {
                if let Some(k) = sample_second(m.t)
                    && let (Some(c), Some(b), Some(g)) = (
                        capacity.get_mut(k),
                        busy.get_mut(k),
                        budget_capacity.get_mut(k),
                    )
                {
                    *c = m.capacity as i64;
                    *b = i64::from(m.busy_permille);
                    *g = m.budget_capacity.get(&swarm).map_or(-1, |&x| x as i64);
                }
            }
        }
        let at = |k: usize| start + Duration::from_millis(k as u64 * 1000 + 500);
        let avail: Vec<i64> = (0..n)
            .map(|k| self.upload_cap_at(seed, at(k)).map_or(-1, |c| c as i64))
            .collect();
        let copies: Vec<i64> = (0..n)
            .map(|k| {
                self.hosts.get(seed).map_or(-1, |h| {
                    h.runner
                        .seed_changes
                        .iter()
                        .rev()
                        .find(|(t, s, _)| *s == swarm && *t <= at(k))
                        .map_or(0, |(_, _, x)| x.copies as i64)
                })
            })
            .collect();
        let host = self.scenario.hosts.get(seed);
        let mut seed_up = vec![format!(
            "[0,{}]",
            host.and_then(|h| h.site).map_or(0, |s| s.profile.up)
        )];
        for &(t, rate) in host.map_or(&[][..], |h| &h.up_steps[..]) {
            seed_up.push(format!(
                "[{:.1},{rate}]",
                t.saturating_sub(start).as_secs_f64()
            ));
        }
        let viewer_up: u64 = viewers.iter().filter_map(|v| self.upload_cap(v.host)).sum();
        let media = self.media.get(swarm).and_then(Option::as_ref);
        let frame = media.map_or(crate::stream::FRAME_LEN as u64, |_| {
            spec.options.chunk_size as u64
        });
        let hostile: Vec<i64> = viewers
            .iter()
            .enumerate()
            .filter(|(_, v)| matches!(self.class(v.host), HostClass::Hostile(_)))
            .map(|(i, _)| i as i64)
            .collect();
        // The legacy controller's columns, none under another.
        let legacy = |v: Vec<i64>| if self.legacy() { v } else { vec![-1; n] };
        let mut cols = vec![
            (cols::Seconds::Present, present),
            (cols::Seconds::Hits, legacy(hits)),
            (cols::Seconds::Misses, legacy(misses)),
            (cols::Seconds::Pruned, legacy(pruned)),
            (cols::Seconds::Parents, legacy(parents)),
            (cols::Seconds::Capacity, capacity),
            (cols::Seconds::Busy, busy),
            (cols::Seconds::Avail, avail),
            (cols::Seconds::Copies, legacy(copies)),
            (cols::Seconds::Sent, legacy(sent)),
            (cols::Seconds::Pushed, legacy(pushed)),
            (cols::Seconds::SeedOvh, seed_ovh),
            (cols::Seconds::ViewerOvh, viewer_ovh),
            (cols::Seconds::BudgetCapacity, budget_capacity),
        ];
        // A media swarm's chunks sent each second, those holding media, by
        // their first byte (`written`, what `frames` counts): its other
        // chunks are data-less.
        if let Some(m) = media {
            let mut written = vec![0i64; n];
            for &t in &m.times {
                if let Some(w) = second(Duration::from_millis(t)).and_then(|i| written.get_mut(i)) {
                    *w += 1;
                }
            }
            cols.push((cols::Seconds::Written, written));
        }
        Some(SeriesData {
            rate: self.swarm_rate(swarm) as u64,
            chunk: spec.options.chunk_size as u64,
            frame,
            secs: spec.stop.saturating_sub(start).as_secs(),
            seed_up,
            viewer_up,
            lag: lags,
            frames,
            missed,
            cols,
            hostile,
        })
    }

    /// A media swarm's columns ([`crate::MediaSpec`]): its encoder and
    /// policy, the chunks per unit, the media and stream rates, units
    /// signed a second (each peer's signature verifications), each media
    /// chunk's wait to be signed, the honest viewers' lag from their
    /// chunks' signing ([`Report::signed_lag`]), and every host's upload
    /// per media byte per viewer.
    fn media_cols(&self, swarm: usize, j: &mut JsonRow) {
        let (Some(spec), Some(Some(m))) = (self.scenario.swarms.get(swarm), self.media.get(swarm))
        else {
            return;
        };
        let Some(media) = spec.media else { return };
        let secs = spec.stop.saturating_sub(spec.start).as_secs_f64().max(1e-9);
        let waits = Percentiles::of(m.sign_waits.iter().copied());
        let uploaded: u64 = self.hosts.iter().map(|h| h.uploaded).sum();
        let viewers = spec.viewers.len().max(1) as f64;
        j.str(RowText::Media, &media.encoder.to_string())
            .str(RowText::Sign, &media.sign.to_string())
            .int(RowInt::Unit, m.unit_chunks)
            .num(RowNum::MediaKbit, m.media_bytes as f64 * 8e-3 / secs)
            .num(RowNum::SentKbit, m.sent_bytes as f64 * 8e-3 / secs)
            .num(
                RowNum::StreamPerMedia,
                m.sent_bytes as f64 / m.media_bytes.max(1) as f64,
            )
            .num(RowNum::UnitsPerS, m.units as f64 / secs)
            .int(RowInt::SignWaitP50Ms, u64::from(waits.p50))
            .int(RowInt::SignWaitP99Ms, u64::from(waits.p99))
            .num(
                RowNum::WirePerMedia,
                uploaded as f64 / (m.media_bytes.max(1) as f64 * viewers),
            );
        if let Some(lag) = self.signed_lag(swarm) {
            j.int(RowInt::SignedLagP50Ms, u64::from(lag.p50))
                .int(RowInt::SignedLagP99Ms, u64::from(lag.p99));
        }
    }
}

/// A swarm's run second by second ([`Report::series_data`]): its stream,
/// each viewer's `lag` and `frames` by second, and the per-second columns
/// in the `seconds` table's order.
pub(crate) struct SeriesData {
    pub rate: u64,
    pub chunk: u64,
    pub frame: u64,
    pub secs: u64,
    /// `[s, bytes per second]` pairs, as `series_meta.json` writes them.
    pub seed_up: Vec<String>,
    pub viewer_up: u64,
    pub lag: Vec<Vec<i64>>,
    pub frames: Vec<Vec<i64>>,
    pub missed: Vec<Vec<i64>>,
    pub cols: Vec<(cols::Seconds, Vec<i64>)>,
    /// The hostile viewers' places in `lag` and `frames`.
    pub hostile: Vec<i64>,
}

impl SeriesData {
    /// The seconds in the series.
    pub fn len(&self) -> usize {
        self.cols.first().map_or(0, |(_, v)| v.len())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing, clippy::unwrap_used)]

    use std::collections::BTreeSet;

    use strims_node::SwarmKey;
    use strims_ppspp::SwarmControllerKind;

    use super::*;
    use crate::report::HostReport;
    use crate::spec::{Scenario, SwarmSpec};
    use crate::stats::MeterSample;
    use strims_wan::{Access, City, Region, Site};

    /// A seed on a 1000 B/s uplink that halves from 20 s to 60 s, its
    /// meter reading `capacity(s)` each second of a 100 s stream.
    fn seed_reading(capacity: impl Fn(u64) -> u64) -> Report {
        let mut s = Scenario::new("tracking");
        let seed = s.host_at(
            "seed",
            Site::new(City::Chicago, Access::Cable).with_up(1000),
        );
        let viewer = s.host_at("v", Site::new(City::Chicago, Access::Cable));
        s.hosts[seed].uplink = None;
        s.hosts[seed].up_steps = vec![
            (Duration::from_secs(20), 500),
            (Duration::from_secs(60), 1000),
        ];
        s.swarm(SwarmSpec::live(
            seed,
            vec![viewer],
            1024,
            Duration::ZERO,
            Duration::from_secs(100),
        ));
        let mut host = HostReport::default();
        host.runner.meter = (0..100)
            .map(|t| MeterSample {
                t: Duration::from_secs(t),
                asked: Duration::from_secs(t),
                capacity: capacity(t),
                ..MeterSample::default()
            })
            .collect();
        Report {
            scenario: s,
            seed: 1,
            trace_hash: String::new(),
            trace: Vec::new(),
            sim_secs: 0.0,
            wall_secs: 0.0,
            viewers: Vec::new(),
            hosts: vec![host, HostReport::default()],
            written: Vec::new(),
            media: Vec::new(),
            vpn: None,
            memory: None,
            violations: Vec::new(),
            wan: None,
            wire_bins: Vec::new(),
            wire_unmeasured: Vec::new(),
            sim: "strims-sim",
            wire_ends: std::collections::BTreeMap::new(),
            sockets: Vec::new(),
            parent_losses: Vec::new(),
            parent_changes: Vec::new(),
            parent_checks: Vec::new(),
            loops: None,
            skipped_faults: Vec::new(),
        }
    }

    /// The live window is the store's bytes over the stream's rate: a
    /// 1 KiB frame every 250 ms in a window of `LIVE_WINDOW` 1 KiB chunks
    /// is 256 s of stream, and the calibration's `WAN_WINDOW` at
    /// `WAN_RATE` 16 s, in 4 KiB chunks too (`with_chunks` keeps the
    /// window's bytes).
    #[test]
    fn live_window_is_the_stores_bytes_over_the_rate() {
        use crate::calibration::{WAN_RATE, WAN_WINDOW};
        let mut r = seed_reading(|_| 0);
        assert_eq!(r.live_window_ms(0), Some(256_000));
        assert_eq!(r.live_window_ms(1), None);
        let (seed, viewers) = (
            r.scenario.swarms[0].seed,
            r.scenario.swarms[0].viewers.clone(),
        );
        let wan = SwarmSpec::live(
            seed,
            viewers,
            WAN_RATE,
            Duration::ZERO,
            Duration::from_secs(100),
        )
        .with_live_window(WAN_WINDOW);
        r.scenario.swarms[0] = wan.clone();
        assert_eq!(r.live_window_ms(0), Some(16_000));
        r.scenario.swarms[0] = wan.with_chunks(4096, 32768).unwrap();
        assert_eq!(r.live_window_ms(0), Some(16_000));
    }

    /// A media swarm's ring moves a whole unit at each signing, whatever
    /// data the unit holds. `WAN_WINDOW`'s 4 MiB, in 4 KiB chunks signed 8
    /// at a time, of a 128 kbit/s encoder's units signed every 200 ms
    /// (`128c`, `u8,t200`: 5 units of 32 KiB a second, 16 kB of data) span
    /// 25.6 s, not the 262 s that 16 kB a second of data would fill. Units
    /// signed full alone at `WAN_RATE` span the 16 s of their data.
    #[test]
    fn live_window_of_media_is_the_ring_over_its_units() {
        use crate::calibration::{WAN_RATE, WAN_WINDOW};
        use crate::report::MediaLog;
        use strims_wan::live::{Encoder, Sign};
        let mut r = seed_reading(|_| 0);
        let secs = 100;
        let s = &r.scenario.swarms[0];
        r.scenario.swarms[0] = SwarmSpec::live(
            s.seed,
            s.viewers.clone(),
            WAN_RATE,
            Duration::ZERO,
            Duration::from_secs(secs),
        )
        .with_live_window(WAN_WINDOW)
        .with_chunks(4096, 32768)
        .unwrap()
        .with_media(
            Encoder::parse("128c").unwrap(),
            Sign::parse("u8,t200").unwrap().unwrap(),
        );
        assert_eq!(r.scenario.swarms[0].options.chunks_per_signature, 8);
        let log = |units: u64, sent_bytes: u64| MediaLog {
            units,
            sent_bytes,
            unit_chunks: 8,
            chunk: 4096,
            ..MediaLog::default()
        };
        r.media = vec![Some(log(5 * secs, 16_000 * secs))];
        assert_eq!(r.live_window_ms(0), Some(25_600));
        r.media = vec![Some(log(8 * secs, 8 * 32768 * secs))];
        assert_eq!(r.live_window_ms(0), Some(16_000));
        r.media = vec![Some(log(0, 0))];
        assert_eq!(r.live_window_ms(0), None);
    }

    /// A seed (0), three honest viewers (1-3) and a hostile host (4), each
    /// reporting `links` (by host) at every second from 10 s to 19 s.
    fn linked(links: [&[HostIx]; 5]) -> Report {
        let mut s = Scenario::new("net");
        let hosts: Vec<HostIx> = (0..5).map(|i| s.host(&format!("h{i}"), None)).collect();
        s.hosts[4].class = HostClass::Hostile("test");
        s.swarm(SwarmSpec::live(
            hosts[0],
            vec![1, 2, 3, 4],
            1024,
            Duration::ZERO,
            Duration::from_secs(20),
        ));
        let mut r = seed_reading(|_| 0);
        r.scenario = s;
        r.hosts = links
            .iter()
            .map(|ns| HostReport {
                neighbours: (10..20)
                    .map(|t| (Duration::from_secs(t), ns.to_vec()))
                    .collect(),
                ..HostReport::default()
            })
            .collect();
        r
    }

    /// A seed (0) and a chain of four viewers, each the parent of the
    /// next, their uplinks falling down the chain and their links the
    /// chain's, every second from 10 s to 19 s.
    #[test]
    fn capacity_position_ranks_uplinks_against_depth_and_hops() {
        let mut s = Scenario::new("chain");
        let seed = s.host("seed", Some(9_000));
        let vs: Vec<HostIx> = [4_000, 3_000, 2_000, 1_000]
            .iter()
            .enumerate()
            .map(|(i, &up)| s.host(&format!("v{i}"), Some(up)))
            .collect();
        s.swarm(SwarmSpec::live(
            seed,
            vs.clone(),
            1024,
            Duration::ZERO,
            Duration::from_secs(20),
        ));
        let mut r = seed_reading(|_| 0);
        r.scenario = s;
        let parent = |h: HostIx| if h == 1 { 0 } else { h - 1 };
        r.hosts = (0..5)
            .map(|h: HostIx| HostReport {
                neighbours: (10..20)
                    .map(|t| {
                        (
                            Duration::from_secs(t),
                            if h == 4 { vec![3] } else { vec![h + 1] },
                        )
                    })
                    .collect(),
                transfers: (0..20)
                    .map(|t| {
                        let x = strims_testbed::transfer::TransferSample {
                            parent_peers: Some(if h == 0 {
                                vec![None]
                            } else {
                                vec![Some(parent(h))]
                            }),
                            children: Some(usize::from(h < 4)),
                            ..Default::default()
                        };
                        (Duration::from_secs(t), 0, x)
                    })
                    .collect(),
                ..HostReport::default()
            })
            .collect();
        let got: BTreeMap<&str, f64> = r
            .capacity_position(0)
            .into_iter()
            .map(|(k, v)| (k.name(), v))
            .collect();
        assert!((got["cap_depth_rho"] + 1.0).abs() < 1e-9, "{got:?}");
        assert!((got["cap_hops_rho"] + 1.0).abs() < 1e-9, "{got:?}");
        assert_eq!(got["seed_nbr_up_p50"], 4_000.0);
        assert_eq!(got["depth1_up_p50"], 4_000.0);
        assert_eq!(got["top_seed_link_s"], 10.0);
    }

    #[test]
    fn eclipse_counts_viewers_cut_off_by_hostile_hosts() {
        // 1 links the seed and 2; 3 has only the hostile host, through
        // which 2's path would go too: 3 is eclipsed, and cut off.
        let r = linked([&[1], &[0, 2], &[1, 4], &[4], &[2, 3]]);
        let [eclipsed, cut] = r.eclipse();
        assert!((eclipsed - 1.0 / 3.0).abs() < 1e-9, "{eclipsed}");
        assert!((cut - 1.0 / 3.0).abs() < 1e-9, "{cut}");
        assert_eq!(r.link_counts(), [2, 2]);
        // Links reported by one end count for both.
        let r = linked([&[], &[0], &[1], &[2], &[]]);
        assert_eq!(r.eclipse(), [0.0, 0.0]);
    }

    /// A viewer reads a frame every 250 ms 100 ms after its write, for
    /// 10 s, then nothing for 10 s, then again to the stream's end.
    #[test]
    fn a_viewer_that_reads_nothing_falls_behind_each_second() {
        let mut r = seed_reading(|_| 0);
        r.scenario.swarms[0] =
            SwarmSpec::live(0, vec![1], 4096, Duration::ZERO, Duration::from_secs(100));
        let mut stats = crate::stream::ViewerStats::default();
        stats.lags = (0..40).chain(80..400).map(|seq| (seq, 100)).collect();
        let v = crate::report::ViewerReport {
            host: 1,
            name: "v".into(),
            swarm: 0,
            stats,
        };
        let lag = r.lag_by_second(0, &v);
        assert_eq!(lag.len(), 100);
        assert_eq!(lag[9], Some(100));
        assert_eq!(lag[10], Some(1100));
        assert_eq!(lag[19], Some(10_100));
        assert_eq!(lag[20], Some(100));
        // It stays through departures from 8 s: over the target from 11 s
        // to 19 s, each second's lag read through the sketch.
        r.viewers = vec![v];
        r.scenario.departures = Some("50:8:2".parse().unwrap());
        let rec = r.departure_recovery(0).unwrap();
        let over: u64 = (2..=10)
            .map(|j| sketch::floor_u64(j * 1000 + 100) - 1250)
            .sum();
        assert_eq!(
            rec,
            Recovery {
                stayed: 1,
                stranded: 1,
                peak_ms: 100,
                excess_ms_s: over,
                recover_ms: 12_000,
                censored: false,
            }
        );
    }

    #[test]
    fn tracking_counts_the_samples_off_until_the_next_change() {
        let r = seed_reading(|t| match t {
            30..=64 => 500,
            66 => 600,
            _ => 1000,
        });
        // The truth is the second before's mean rate, in a full TCP
        // segment's share of it (no sample was near saturation): the step
        // at 20 s shows from then on.
        let share = crate::report::full_share(&r.scenario.hosts[0]);
        let at = |ms: u64| r.upload_cap_at(0, Duration::from_millis(ms));
        let of = |rate: f64| Some((rate * share) as u64);
        assert_eq!(at(20_000), of(1000.0));
        assert_eq!(at(20_500), of(750.0));
        assert_eq!(at(21_000), of(500.0));
        let t = r.tracking(&r.seeds());
        assert_eq!(t.len(), 2);
        // 21-29 of 20-59 read twice the half rate.
        assert!(t[0].drop);
        assert!((t[0].off - 0.225).abs() < 1e-9, "{}", t[0].off);
        // 61-64 and 66 of 60-99 read off the full rate.
        assert!(!t[1].drop);
        assert!((t[1].off - 0.125).abs() < 1e-9, "{}", t[1].off);
    }

    /// The seed of [`seed_reading`] on a trace of 10 bytes every 10 ms
    /// (1000 B/s) for its 100 s period in place of its rate, but none
    /// strictly within each of `gaps` (in ms).
    fn seed_on_gaps(gaps: &[(i64, i64)], capacity: impl Fn(u64) -> u64) -> Report {
        let mut r = seed_reading(capacity);
        r.scenario.duration = Duration::from_secs(110);
        let ops = (0..10_000i64)
            .map(|k| k * 10)
            .filter(|&ms| !gaps.iter().any(|&(a, b)| ms > a && ms < b))
            .map(|ms| (strims_base::time::Duration::from_millis(ms), 10.0));
        let cap = strims_wan::capacity::Capacity::new(
            ops,
            Some(strims_base::time::Duration::from_secs(100)),
            1.0,
        )
        .unwrap()
        .starting(crate::wan::sim_time(Duration::ZERO));
        let seed = &mut r.scenario.hosts[0];
        seed.up_steps.clear();
        seed.up_capacity = Some(std::sync::Arc::new(cap));
        r
    }

    /// Over an outage (none from 40 s to 44 s) the truth is 0: a sample
    /// there has no ratio, so the seed meter's ratios leave it out, and its
    /// outage share counts it and its outage readings keep what it read; a
    /// sample without a reading is left out of both, as of the ratios. The
    /// outage is a drop at its last opportunity and a rise at its next, and
    /// over it every sample is off, one without a reading too. A half
    /// second's gap
    /// (from 70 s) is neither. The row writes the share and the readings'
    /// quantiles.
    #[test]
    fn an_outage_is_scored_apart_from_the_meters_ratios() {
        let r = seed_on_gaps(&[(40_000, 44_000), (70_000, 70_500)], |t| match t {
            41 => 0,
            42 => 700,
            43 => 900,
            71 => 500,
            _ => 1000,
        });
        let at = |s: u64| r.upload_cap_at(0, Duration::from_secs(s));
        assert!(at(40).unwrap() > 0);
        assert_eq!([at(41), at(42), at(43)], [Some(0); 3]);
        // (43, 44 s] holds the opportunity at 44 s alone.
        assert!(at(44).unwrap() > 0 && at(44) < at(45));
        assert!(at(71).unwrap() > 0);
        assert_eq!(
            r.upload_changes(0),
            [
                (Duration::from_secs(40), true),
                (Duration::from_secs(44), false)
            ]
        );
        // The window is 25-99 s: 75 samples, 74 with a reading, 2 of those
        // over the outage.
        let (capacity, _) = r.seed_meter(0);
        assert_eq!(capacity.len(), 72);
        let (share, over) = r.seed_outages(0).unwrap();
        assert!((share - 2.0 / 74.0).abs() < 1e-9, "{share}");
        assert_eq!(over, [700, 900]);
        // 41-43 of 40-43 are off, 41 without a reading; of 44-99, 44 reads
        // 1000 of 10 and 71 half the rate over the half second's gap, on.
        let t = r.tracking(&r.seeds());
        assert_eq!(t.len(), 2);
        assert!(t[0].drop && !t[1].drop);
        assert!((t[0].off - 0.75).abs() < 1e-9, "{}", t[0].off);
        assert!((t[1].off - 1.0 / 56.0).abs() < 1e-9, "{}", t[1].off);
        let row: serde_json::Value = serde_json::from_str(&r.row("t", None)).unwrap();
        assert_eq!(row["meter_seed_outage_share"].as_f64(), Some(share));
        assert_eq!(
            row["meter_seed_outage_over_bps_p50"].as_u64(),
            Some(sketch::floor_u64(700))
        );
        assert_eq!(
            row["meter_seed_outage_over_bps_p90"].as_u64(),
            Some(sketch::floor_u64(900))
        );
        assert_eq!(row["meter_off_drop_n_seeds"].as_u64(), Some(1));
        assert_eq!(row["meter_off_rise_n_seeds"].as_u64(), Some(1));
        // Without a truth of 0 the share is 0 and there are no readings.
        let r = seed_reading(|_| 1000);
        assert_eq!(r.seed_outages(0), Some((0.0, Vec::new())));
        let row: serde_json::Value = serde_json::from_str(&r.row("t", None)).unwrap();
        assert_eq!(row["meter_seed_outage_share"].as_f64(), Some(0.0));
        assert!(row.get("meter_seed_outage_over_bps_p50").is_none());
    }

    /// A role whose hosts' available upload only fell has its drops' reading
    /// and no rises': the row leaves the rises' median and largest out and
    /// counts none of them; a role without changes has neither.
    #[test]
    fn a_direction_without_changes_has_no_tracking_reading() {
        let mut r = seed_reading(|t| match t {
            30..=64 => 500,
            _ => 1000,
        });
        r.scenario.hosts[0].up_steps.truncate(1);
        let t = r.tracking(&r.seeds());
        assert_eq!(t.len(), 1);
        assert!(t[0].drop);
        let row: serde_json::Value = serde_json::from_str(&r.row("t", None)).unwrap();
        let off = row["meter_off_drop_seeds"].as_array().unwrap();
        assert_eq!(off.len(), 2);
        assert!(off.iter().all(|x| x.as_f64().unwrap() > 0.0), "{off:?}");
        assert_eq!(row["meter_off_drop_n_seeds"].as_u64(), Some(1));
        assert!(row.get("meter_off_rise_seeds").is_none(), "{row}");
        assert_eq!(row["meter_off_rise_n_seeds"].as_u64(), Some(0));
        for name in ["drop", "rise"] {
            for k in [
                format!("meter_off_{name}_accepting"),
                format!("meter_off_{name}_n_accepting"),
            ] {
                assert!(row.get(&k).is_none(), "{k}");
            }
        }
    }

    /// Two outages that share the opportunity between them (at 44 s) are a
    /// drop, a rise and a drop at 44 s and a rise: the first's rise holds no
    /// sample before the second's drop, which takes 44-46 s.
    #[test]
    fn outages_that_share_an_opportunity_keep_each_change() {
        let r = seed_on_gaps(&[(40_000, 44_000), (44_000, 47_000)], |_| 1000);
        let s = Duration::from_secs;
        assert_eq!(
            r.upload_changes(0),
            [(s(40), true), (s(44), false), (s(44), true), (s(47), false)]
        );
        let t = r.tracking(&r.seeds());
        let at: Vec<(Duration, bool)> = t.iter().map(|x| (x.at, x.drop)).collect();
        assert_eq!(at, [(s(40), true), (s(44), true), (s(47), false)]);
        // 44 reads 1000 of its 10 bytes' second, 45 and 46 1000 of nothing.
        assert!((t[1].off - 1.0).abs() < 1e-9, "{}", t[1].off);
    }

    /// A seed (0), three honest viewers (1-3) and a hostile one (4) on a
    /// stream of 16 KiB/s (16 1 KiB chunks a second) from 0 to `stop` s,
    /// each host's transfer samples those `sample` gives (time in s, host).
    fn five(stop: u64, sample: impl Fn(u64, HostIx) -> Option<TransferSample>) -> Report {
        let mut s = Scenario::new("five");
        let hosts: Vec<HostIx> = (0..5).map(|i| s.host(&format!("h{i}"), None)).collect();
        s.hosts[4].class = HostClass::Hostile("test");
        s.swarm(SwarmSpec::live(
            hosts[0],
            vec![1, 2, 3, 4],
            16 * 1024,
            Duration::ZERO,
            Duration::from_secs(stop),
        ));
        let mut r = seed_reading(|_| 0);
        r.scenario = s;
        r.hosts = hosts
            .iter()
            .map(|&h| HostReport {
                transfers: (0..=stop)
                    .filter_map(|t| Some((Duration::from_secs(t), 0, sample(t, h)?)))
                    .collect(),
                ..HostReport::default()
            })
            .collect();
        r
    }

    /// Over the window from 25 s (`STARTUP_SECS`) to the stream's 40 s end:
    /// viewer 1 holds every stream from the seed, meets 8 of the 16
    /// deadlines due from 30 s to 31 s and restarts at 35 s; viewer 3 holds
    /// from the seed too, with a 4 s gap in its samples (29-31 s); viewer
    /// 2's parent is viewer 1; the hostile viewer holds from the seed and
    /// misses every deadline.
    #[test]
    fn relays_and_whole_copy_holders_read_the_honest_viewers_transfers() {
        let r = five(40, |t, h| {
            let after = |from: u64| 16 * t.saturating_sub(from);
            let (parent, children, hits, misses) = match h {
                0 => (None, 3, 0, 0),
                1 => match t {
                    31..=34 => (Some(0), 1, after(25) - 8, 8),
                    35.. => (Some(0), 1, after(35), 0),
                    _ => (Some(0), 1, after(25), 0),
                },
                // Outside the window it relays, which doesn't count.
                2 => (Some(1), usize::from(t < 25), after(0), 0),
                3 if (29..=31).contains(&t) => return None,
                3 if t >= 32 => (Some(0), usize::from(t >= 35), after(25) - 64, 0),
                3 => (Some(0), 0, after(25), 0),
                _ => (Some(0), 5, 0, after(0)),
            };
            Some(TransferSample {
                parent_peers: Some(vec![parent]),
                children: Some(children),
                hits: Some(hits),
                misses: Some(misses),
                ..TransferSample::default()
            })
        });
        // Viewer 3's hits stand still over its gap: 25-28 s and 32-40 s,
        // the gap left out, are 11 intervals none short; viewer 1's 15 less
        // the restart's, where its counters fall, are 14, one short.
        let short = r.holder_short(0).unwrap();
        assert!((short - 1.0 / 25.0).abs() < 1e-9, "{short}");
        // Samples in the window: viewer 1's 16 all relaying, viewer 2's 16
        // none, viewer 3's 13 with 6 from 35 s.
        let relays = r.relay_share(0).unwrap();
        assert!((relays - 22.0 / 45.0).abs() < 1e-9, "{relays}");
        // No window on a stream no longer than its startup.
        let r = five(20, |_, _| Some(TransferSample::default()));
        assert_eq!(r.relay_share(0), None);
        assert_eq!(r.holder_short(0), None);
    }

    /// A whole-copy holder whose on-time pushes swing between 12 and 20 an
    /// interval around the stream's 16 a second, as samples cut through the
    /// bursts they come in, with no deadline missed: never short, where a
    /// count of the chunks published would have it short in every other
    /// interval. Missing 4 of the 16 due from 30 s to 31 s makes it short in
    /// that one alone.
    #[test]
    fn holders_are_short_only_where_their_deadlines_were_missed() {
        let swing = |t: u64| {
            (0..t)
                .map(|k| if k % 2 == 0 { 12 } else { 20 })
                .sum::<u64>()
        };
        let r = five(40, |t, h| {
            (h == 1).then(|| TransferSample {
                parent_peers: Some(vec![Some(0)]),
                hits: Some(swing(t)),
                misses: Some(0),
                ..TransferSample::default()
            })
        });
        assert_eq!(r.holder_short(0), Some(0.0));
        let r = five(40, |t, h| {
            (h == 1).then(|| TransferSample {
                parent_peers: Some(vec![Some(0)]),
                hits: Some(swing(t)),
                misses: Some(if t >= 31 { 4 } else { 0 }),
                ..TransferSample::default()
            })
        });
        let short = r.holder_short(0).unwrap();
        assert!((short - 1.0 / 15.0).abs() < 1e-9, "{short}");
        // The short interval's share is 12 of 16, the median the others' 1.
        assert_eq!(r.holder_copy(0), Some(1.0));
        let r = five(40, |t, h| {
            (h == 1).then(|| TransferSample {
                parent_peers: Some(vec![Some(0)]),
                hits: Some(12 * t),
                misses: Some(4 * t),
                ..TransferSample::default()
            })
        });
        assert_eq!(
            (r.holder_short(0), r.holder_copy(0)),
            (Some(1.0), Some(0.75))
        );
    }

    /// The five hosts' run (see [`five`]) under the legacy controller if
    /// `legacy`, else under another.
    fn five_under(legacy: bool) -> Report {
        use strims_node::event::{LegacyBin, NodeBin, SwarmBin};
        let sample = |t: u64, h: HostIx| {
            let n = |x: u64| legacy.then_some(x);
            Some(TransferSample {
                chunks_sent: n(if h == 0 { 64 * t } else { 0 }),
                pushed_chunks: n(if h == 0 { 48 * t } else { 0 }),
                children: legacy.then_some(if h == 0 { 4 } else { 0 }),
                parents: legacy.then_some(usize::from(h > 0)),
                parent_peers: legacy.then(|| vec![(h > 0).then_some(0)]),
                hits: n(if h > 0 { 16 * t } else { 0 }),
                misses: n(0),
                late: n(0),
                opens: n(u64::from(h > 0)),
                declined: n(0),
                open_timeouts: n(0),
                shed: n(0),
                pruned: n(0),
                switched: n(0),
                accepted: n(if h == 0 { 4 } else { 0 }),
                rejected: n(0),
                sheds_sent: n(0),
                stale_drops: n(0),
                parent_lag: legacy.then(Vec::new),
                peers: Vec::new(),
                overhead: 100 * t,
            })
        };
        let mut r = five(40, sample);
        r.scenario.transfer_samples = true;
        r.viewers = (1..5)
            .map(|h| reader(h, 0, vec![(0, 100), (1, 200)]))
            .collect();
        if !legacy {
            r.scenario.controller = SwarmControllerKind::unregistered("other");
        }
        for (h, host) in r.hosts.iter_mut().enumerate() {
            let last = if h == 0 { 40 } else { 20 };
            host.node_bins = (0..=last)
                .map(|k| {
                    let sw = SwarmBin {
                        swarm: SwarmKey::default(),
                        upload_capacity: Some(5000),
                        upload_busy_permille: Some(100),
                        legacy: legacy.then(|| LegacyBin {
                            hits: 16 * k,
                            misses: 0,
                            pruned: 0,
                            switched: 0,
                            shed: 0,
                            sheds_sent: 0,
                            parents: 1,
                            seed_copies: 0,
                            seed_budget_capacity: 0,
                            counters: strims_ppspp::SwarmCounters::default(),
                        }),
                    };
                    let b = NodeBin {
                        at: strims_base::time::Time::from_unix_millis(0),
                        swarms: vec![sw],
                        outbound: strims_ppspp::ChannelMetrics {
                            data_bytes: 1000 * k,
                            ..Default::default()
                        },
                        bytes_written: 1100 * k,
                    };
                    crate::report::NodeBinRecord {
                        bin: k,
                        incarnation: 1,
                        counters: strims_testbed::record::bin_counters(&b, &sw),
                        waits: strims_testbed::record::bin_waits(&sw),
                    }
                })
                .collect();
        }
        r.hosts[0].runner.swarms = vec![crate::stats::SwarmCounters {
            chunks_sent: 100,
            pushed_chunks: 75,
            ..Default::default()
        }];
        r
    }

    /// Under another controller, the row, the `seconds` columns and the
    /// summary leave out the legacy controller's measures.
    #[test]
    fn another_controller_leaves_the_legacy_measures_out() {
        let (mut legacy, mut other) = (five_under(true), five_under(false));
        for r in [&mut legacy, &mut other] {
            r.scenario.departures = Some("50:8:2".parse().unwrap());
            r.scenario.hosts[0].uplink = Some(1000);
            let children: BTreeMap<usize, usize> =
                r.legacy().then_some((0, 4)).into_iter().collect();
            r.hosts[0].runner.meter = (0..40)
                .map(|t| MeterSample {
                    t: Duration::from_secs(t),
                    asked: Duration::from_secs(t),
                    capacity: 800,
                    children: children.clone(),
                    ..MeterSample::default()
                })
                .collect();
        }
        let keys = |r: &Report| -> BTreeSet<String> {
            let row: serde_json::Value = serde_json::from_str(&r.row("t", None)).unwrap();
            row.as_object().unwrap().keys().cloned().collect()
        };
        let (with, without) = (keys(&legacy), keys(&other));
        assert!(without.is_subset(&with), "{:?}", without.difference(&with));
        let gone: Vec<&String> = with.difference(&without).collect();
        for k in [
            "parent_lost",
            "n_accepting",
            "standing_accepting",
            "peak_committed",
            "have_lazy_out_share",
            "duplicates",
            "push_hits",
            "push_misses",
            "parent_changes_per_min",
            "timeouts_honest",
            "wasted",
            "fanout_p50",
        ] {
            assert!(
                !without.contains(k),
                "{k} under another controller: gone {gone:?}"
            );
        }
        assert!(gone.len() >= 10, "{gone:?}");
        for k in ["delivery", "lag_p50_ms", "seed_up_share"] {
            assert_eq!(with.contains(k), without.contains(k), "{k}");
        }
        let col = |r: &Report, c: cols::Seconds| {
            let s = r.series_data(0).unwrap();
            s.cols.iter().find(|(n, _)| *n == c).unwrap().1.clone()
        };
        for c in [
            cols::Seconds::Hits,
            cols::Seconds::Parents,
            cols::Seconds::Sent,
        ] {
            assert!(col(&other, c).iter().all(|&x| x == -1), "{c:?}");
            assert!(col(&legacy, c).iter().any(|&x| x >= 0), "{c:?}");
        }
        assert_eq!(
            col(&other, cols::Seconds::Present),
            col(&legacy, cols::Seconds::Present)
        );
        assert_eq!(
            col(&other, cols::Seconds::SeedOvh),
            col(&legacy, cols::Seconds::SeedOvh)
        );
        let (with, without) = (legacy.summary(), other.summary());
        for line in [
            "seed distinct ratio",
            "runner peaks",
            "peak committed/cap",
            "parents lost",
        ] {
            assert!(with.contains(line), "{line}: {with}");
        }
        for line in [
            "seed distinct ratio",
            "duplicates",
            "runner peaks",
            " push: ",
            "peak committed/cap",
            "parents lost",
        ] {
            assert!(!without.contains(line), "{line}: {without}");
        }
        for line in [
            "swarm 0 runner: seed data share",
            "meter: capacity/cap p10/p50/p90 seeds 0.80/0.80/0.80",
            "departures 50",
        ] {
            assert!(without.contains(line), "{line}: {without}");
        }
    }

    /// Under another controller, the `bins` and `node_bins` columns of the
    /// legacy controller's counters are empty.
    #[test]
    fn another_controllers_bins_leave_the_legacy_counters_empty() {
        let dir = std::env::temp_dir().join(format!("strims-bins-other-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let table = |r: &Report, name: &str| -> Vec<BTreeMap<String, String>> {
            let d = dir.join(format!("{}-{name}", r.legacy()));
            r.write_tables(&d, Duration::from_secs(1), true).unwrap();
            let csv = crate::tables::read_table(&d, name).unwrap();
            let mut lines = csv.lines();
            let head: Vec<&str> = lines.next().unwrap().split(',').collect();
            lines
                .map(|l| {
                    head.iter()
                        .zip(l.split(','))
                        .map(|(h, v)| ((*h).to_owned(), v.to_owned()))
                        .collect()
                })
                .collect()
        };
        let (legacy, other) = (five_under(true), five_under(false));
        let bins = table(&other, "bins");
        let viewers = &bins[5];
        assert_eq!(viewers["present"], "3");
        assert_eq!((&*viewers["hits"], &*viewers["parents"]), ("", ""));
        assert_eq!(viewers["viewer_ovh"], "300");
        assert_eq!(viewers["viewer_data_bytes"], "3000");
        assert_eq!(viewers["viewer_push_waits"], "");
        assert_eq!((&*viewers["capacity"], &*viewers["sent"]), ("5000", ""));
        let late = &bins[30];
        assert_eq!(late["present"], "0");
        assert_eq!(
            (&*late["viewer_ovh"], &*late["viewer_data_bytes"]),
            ("", "")
        );
        assert_eq!(late["seed_data_bytes"], "1000");
        let bins = table(&legacy, "bins");
        assert_eq!((&*bins[5]["hits"], &*bins[5]["parents"]), ("48", "1"));
        assert_eq!((&*bins[30]["hits"], &*bins[30]["viewer_ovh"]), ("0", "0"));
        let nodes = table(&other, "node_bins");
        let seed = nodes.iter().find(|r| r["node"] == "0").unwrap();
        assert_eq!(
            (&*seed["hits"], &*seed["parents"], &*seed["push_waits"]),
            ("", "", "")
        );
        assert_eq!((&*seed["ovh"], &*seed["data_bytes"]), ("100", "1000"));
        let nodes = table(&legacy, "node_bins");
        let seed = nodes.iter().find(|r| r["node"] == "0").unwrap();
        assert_eq!(
            (&*seed["hits"], &*seed["parents"], &*seed["push_waits"]),
            ("16", "1", "0")
        );
        let mut unread = five_under(false);
        let at = |name: &str| {
            crate::report::NODE_BIN_COUNTERS
                .iter()
                .position(|&n| n == name)
                .unwrap()
        };
        for b in &mut unread.hosts[0].node_bins {
            b.counters[at("capacity")] = None;
            b.counters[at("busy")] = None;
        }
        let bins = table(&unread, "bins");
        assert_eq!((&*bins[5]["capacity"], &*bins[5]["busy"]), ("", ""));
        assert_eq!(bins[5]["seed_data_bytes"], "1000");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_seed_pull_share_is_its_answers_among_its_chunks() {
        let mut r = five(40, |_, _| None);
        assert_eq!(r.seed_pull_share(0), None);
        r.hosts[0].runner.swarms = vec![crate::stats::SwarmCounters {
            chunks_sent: 100,
            pushed_chunks: 75,
            ..Default::default()
        }];
        assert_eq!(r.seed_pull_share(0), Some(0.25));
        assert_eq!(r.relay_share(0), None);
    }

    /// The honest viewer reads chunks 0, 1 and 3 (2 never signed) 500, 450
    /// and 400 ms after their first bytes at 0, 100 and 300 ms, signed at
    /// 300, 300 and 600 ms; the hostile viewer's read doesn't count.
    #[test]
    fn signed_lag_runs_from_each_chunks_signing() {
        let mut r = five(10, |_, _| None);
        assert_eq!(r.signed_lag(0), None);
        r.media = vec![Some(crate::report::MediaLog {
            times: vec![0, 100, 200, 300],
            signed: vec![Some(300), Some(300), None, Some(600)],
            ..Default::default()
        })];
        let viewer = |host: HostIx, lags: Vec<(u64, u32)>| {
            let mut stats = crate::stream::ViewerStats::default();
            stats.lags = lags;
            crate::report::ViewerReport {
                host,
                name: format!("h{host}"),
                swarm: 0,
                stats,
            }
        };
        r.viewers = vec![
            viewer(1, vec![(0, 500), (1, 450), (2, 400), (3, 400)]),
            viewer(4, vec![(0, 5000)]),
        ];
        let lag = r.signed_lag(0).unwrap();
        assert_eq!((lag.n, lag.p50, lag.p99), (3, 200, 250));
    }

    /// A viewer of `swarm` on `host` that read `lags` (`(seq, lag)`), each
    /// frame received.
    fn reader(host: HostIx, swarm: usize, lags: Vec<(u64, u32)>) -> crate::report::ViewerReport {
        let mut stats = crate::stream::ViewerStats::default();
        for &(seq, _) in &lags {
            stats.received.insert(seq);
        }
        stats.lags = lags;
        crate::report::ViewerReport {
            host,
            name: format!("h{host}"),
            swarm,
            stats,
        }
    }

    /// Munros of 4 frames, a write each (`five`'s 16 KiB/s in 1 KiB
    /// frames), 160 frames written over its 10 s: viewer 1 reads munro 0
    /// whole, munro 1 without frame 6, and munro 2 whole and frame 10 again
    /// later, then frames past the stream's stop; viewer 2 reads munro 0;
    /// the hostile viewer's read doesn't count.
    #[test]
    fn stripe_lags_take_each_whole_munros_slowest_first_read() {
        let mut r = five(10, |_, _| None);
        r.viewers = vec![
            reader(
                1,
                0,
                vec![
                    (0, 100),
                    (1, 120),
                    (2, 150),
                    (3, 130),
                    (4, 10),
                    (5, 10),
                    (7, 10),
                    (8, 50),
                    (9, 60),
                    (10, 300),
                    (11, 70),
                    (10, 900),
                    (160, 5),
                    (161, 5),
                    (162, 5),
                    (163, 5),
                ],
            ),
            reader(2, 0, (0..4).map(|q| (q, 200)).collect()),
            reader(4, 0, (0..4).map(|q| (q, 5000)).collect()),
        ];
        assert_eq!(r.stripe_lags(0), [150, 200, 300]);
        let row: serde_json::Value = serde_json::from_str(&r.row("t", None)).unwrap();
        assert_eq!(
            (row["stripe_p90_ms"].as_u64(), row["stripe_p99_ms"].as_u64()),
            (Some(300), Some(300))
        );
        // Writes of 4 frames aren't whole munros of 3.
        let mut odd = r.clone();
        odd.scenario.swarms[0].options.chunks_per_signature = 3;
        assert!(odd.stripe_lags(0).is_empty());
        let row: serde_json::Value = serde_json::from_str(&odd.row("t", None)).unwrap();
        assert!(row.get("stripe_p99_ms").is_none(), "{row}");
        // A media swarm's units hold no fixed run of frames.
        r.media = vec![Some(crate::report::MediaLog::default())];
        assert!(r.stripe_lags(0).is_empty());
    }

    /// `five`'s 16 frames a second over 10 s: viewer 1 reads every frame
    /// but 6 (in second 0) and 33 and 34 (in second 2), late; viewer 2
    /// reads none written from 5 s on. Each second's missed frames are
    /// those written in it that the viewer never read, whenever it read
    /// the rest, and they sum to what delivery counts missing.
    #[test]
    fn missed_frames_count_each_seconds_unread_writes() {
        let mut r = five(10, |_, _| Some(TransferSample::default()));
        r.scenario.duration = Duration::from_secs(12);
        let mut w = crate::stream::SeqSet::default();
        for q in 0..160 {
            w.insert(q);
        }
        r.written = vec![w];
        r.viewers = vec![
            reader(
                1,
                0,
                (0..160)
                    .filter(|q| ![6, 33, 34].contains(q))
                    .map(|q| (q, 3000))
                    .collect(),
            ),
            reader(2, 0, (0..80).map(|q| (q, 100)).collect()),
        ];
        let s = r.series_data(0).unwrap();
        assert_eq!(s.missed[0][..10], [1, 0, 2, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(s.missed[1][..10], [0, 0, 0, 0, 0, 16, 16, 16, 16, 16]);
        for (v, m) in r.viewers.iter().zip(&s.missed) {
            let owed = r.owed(v);
            let missing = r.written[0].missing_from(&v.stats.received, owed);
            assert_eq!(m.iter().filter(|&&x| x > 0).sum::<i64>() as u64, missing);
        }
    }

    /// A seed and viewers in Chicago, New York and London, and a hostile
    /// one in Tokyo, in WAN mode, streaming two swarms of 8 frames each.
    #[test]
    fn regions_and_cross_traffic_read_the_honest_viewers() {
        let mut s = Scenario::new("regions");
        let site = |c: City| Site::new(c, Access::Cable);
        let hosts: Vec<HostIx> = [
            City::Chicago,
            City::Chicago,
            City::NewYork,
            City::London,
            City::Tokyo,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, c)| s.host_at(&format!("h{i}"), site(c)))
        .collect();
        s.hosts[4].class = HostClass::Hostile("test");
        let live = |viewers| {
            SwarmSpec::live(
                hosts[0],
                viewers,
                16 * 1024,
                Duration::ZERO,
                Duration::from_millis(500),
            )
        };
        s.swarm(live(vec![1, 2, 3, 4]));
        let mut r = seed_reading(|_| 0);
        r.scenario = s.clone();
        r.hosts = vec![HostReport::default(); 5];
        let mut written = crate::stream::SeqSet::default();
        for q in 0..8 {
            written.insert(q);
        }
        r.written = vec![written.clone(), written];
        r.viewers = vec![
            reader(1, 0, vec![(0, 100), (1, 200)]),
            reader(2, 0, vec![(0, 300), (1, 400)]),
            reader(3, 0, vec![(0, 1000), (1, 50)]),
            reader(4, 0, vec![(0, 9000)]),
        ];
        let regions = r.region_lags(0);
        let p99: Vec<(Region, u32)> = regions.iter().map(|(&g, p)| (g, p.p99)).collect();
        assert_eq!(p99, [(Region::NorthAmerica, 400), (Region::Europe, 1000)]);
        let row: serde_json::Value = serde_json::from_str(&r.row("t", None)).unwrap();
        assert_eq!(row["worst_region_p99_ms"].as_u64(), Some(1000));
        assert!(row.get("cross_delivery").is_none(), "{row}");
        // A second swarm: two honest viewers of 8 frames each, one with 6.
        r.scenario.swarm(live(vec![1, 3, 4]));
        r.viewers.extend([
            reader(1, 1, (0..8).map(|q| (q, 10 * q as u32)).collect()),
            reader(3, 1, (0..6).map(|q| (q, 100)).collect()),
            reader(4, 1, vec![(0, 7000)]),
        ]);
        let (delivery, lag) = r.cross().unwrap();
        assert!((delivery - 14.0 / 16.0).abs() < 1e-9, "{delivery}");
        assert_eq!((lag.n, lag.p50, lag.p99), (14, 60, 100));
        let row: serde_json::Value = serde_json::from_str(&r.row("t", None)).unwrap();
        assert_eq!(row["cross_delivery"].as_f64(), Some(delivery));
        assert_eq!(
            (row["cross_p50_ms"].as_u64(), row["cross_p99_ms"].as_u64()),
            (Some(60), Some(100))
        );
        // Outside WAN mode there are no regions.
        r.scenario.wan = None;
        assert!(r.region_lags(0).is_empty());
        let row: serde_json::Value = serde_json::from_str(&r.row("t", None)).unwrap();
        assert!(row.get("worst_region_p99_ms").is_none(), "{row}");
    }

    #[test]
    fn a_meter_that_never_follows_reads_off_throughout() {
        let r = seed_reading(|_| 1000);
        let t = r.tracking(&r.seeds());
        // The sample at each change's time reads the second before it.
        assert!((t[0].off - 39.0 / 40.0).abs() < 1e-9, "{}", t[0].off);
        assert!((t[1].off - 1.0 / 40.0).abs() < 1e-9, "{}", t[1].off);
    }
}
