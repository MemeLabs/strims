// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The viewer ramp: its steps, the health of each and when it stops.

use rand_core::Rng;
use strims_base::rng::{DetRng, det_rng};
use strims_base::stats::sketch::percentile;
use strims_wan::playout::{DELAYS_MS, play};

use crate::profile::{Allocator, Profile, Share};

/// A unit record a viewer read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Read {
    /// When it was read, in ms from the run's start.
    pub t_ms: i64,
    /// A key unique to the unit within its stream (its track and seq).
    pub seq: u64,
    /// Its read time less its publish time, in ms.
    pub lag_ms: i64,
}

/// The playout delay viewers are scored at: the sims' first.
pub const DELAY_MS: i64 = DELAYS_MS[0];
/// The most of its time a healthy step's viewers stall, and the most of
/// their units that arrive late, pooled and in each stream.
pub const HEALTHY_SHARE: f64 = 0.01;
/// How long a viewer may take from starting to join to playing: past it,
/// a viewer not playing is stalled, and no longer holds a join slot.
pub const STARTUP_GRACE_MS: i64 = 3_000;
/// The load generator's CPU, as a share of its CPUs, past which its
/// viewers' delivery says more about it than the relay.
pub const LOADGEN_BUSY: f64 = 0.85;
/// The relay's busiest thread's CPU, in cores, from which a degraded step
/// is bound by it.
pub const THREAD_BOUND: f64 = 0.9;
/// The weighted viewers of the first step by default.
pub const DEFAULT_START: u32 = 10;
/// A step's length by default.
pub const DEFAULT_STEP_MS: i64 = 30_000;
/// The fewest viewers a step adds; it adds a tenth of its weighted viewers
/// where that is more.
pub const MIN_STEP_VIEWERS: u32 = 10;

/// The ramp's settings.
#[derive(Clone, Copy, Debug)]
pub struct RampConfig {
    /// The first step's weighted viewers.
    pub start: u32,
    pub step_ms: i64,
    /// The most viewers, fixed and weighted, the ramp starts.
    pub max_viewers: u32,
    /// Seeds the joins' offsets.
    pub seed: u64,
}

impl Default for RampConfig {
    fn default() -> RampConfig {
        RampConfig {
            start: DEFAULT_START,
            step_ms: DEFAULT_STEP_MS,
            max_viewers: u32::MAX,
            seed: 1,
        }
    }
}

/// A viewer the ramp starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Join {
    /// The viewer's number, in the order the ramp starts them.
    pub viewer: u32,
    /// Its stream's place in the profile.
    pub stream: usize,
    /// When it starts joining, in ms from the run's start.
    pub at_ms: i64,
}

/// A measurement window, in ms from the run's start: `[start_ms, end_ms)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub start_ms: i64,
    pub end_ms: i64,
}

impl Window {
    pub fn len_ms(self) -> i64 {
        self.end_ms - self.start_ms
    }
}

/// A step of the ramp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub index: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    /// Its last half, where its viewers are scored.
    pub window: Window,
    /// The viewers it starts, by `at_ms`, all in its first third.
    pub joins: Vec<Join>,
    /// The viewers started by its end, fixed and weighted.
    pub viewers: u32,
}

/// The ramp's steps, made one at a time.
#[derive(Debug)]
pub struct Schedule {
    profile: Profile,
    config: RampConfig,
    alloc: Allocator,
    rng: DetRng,
    next: u32,
    viewers: u32,
    weighted: u32,
}

impl Schedule {
    pub fn new(profile: &Profile, config: RampConfig) -> Schedule {
        Schedule {
            alloc: profile.allocator(),
            profile: profile.clone(),
            rng: det_rng(config.seed),
            config,
            next: 0,
            viewers: 0,
            weighted: 0,
        }
    }

    /// The next step; `None` once the ramp holds its most viewers.
    pub fn step(&mut self) -> Option<Step> {
        let index = self.next;
        let room = self.config.max_viewers.saturating_sub(self.viewers);
        let mut streams = Vec::new();
        if index == 0 {
            for (i, s) in self.profile.streams.iter().enumerate() {
                if let Share::Fixed(v) = s.share {
                    streams.extend(std::iter::repeat_n(i, v as usize));
                }
            }
        }
        let grow = if index == 0 {
            self.config.start
        } else {
            MIN_STEP_VIEWERS.max(self.weighted.div_ceil(10))
        };
        let grow = grow.min(room.saturating_sub(u32::try_from(streams.len()).unwrap_or(u32::MAX)));
        streams.truncate(room as usize);
        for _ in 0..grow {
            streams.push(self.alloc.assign());
        }
        if streams.is_empty() && index > 0 {
            return None;
        }
        self.weighted += grow;
        let start_ms = i64::from(index) * self.config.step_ms;
        let third = (self.config.step_ms / 3).max(1);
        let mut joins: Vec<Join> = streams
            .into_iter()
            .map(|stream| {
                let at_ms = start_ms
                    + i64::try_from(self.rng.next_u64() % third.unsigned_abs()).unwrap_or(0);
                Join {
                    viewer: 0,
                    stream,
                    at_ms,
                }
            })
            .collect();
        joins.sort_by_key(|j| j.at_ms);
        for j in &mut joins {
            j.viewer = self.viewers;
            self.viewers += 1;
        }
        self.next += 1;
        let end_ms = start_ms + self.config.step_ms;
        Some(Step {
            index,
            start_ms,
            end_ms,
            window: Window {
                start_ms: start_ms + self.config.step_ms / 2,
                end_ms,
            },
            joins,
            viewers: self.viewers,
        })
    }
}

/// A viewer's playout at [`DELAY_MS`]: its stalls, and where its playback
/// started and its last unit plays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Playback {
    stalls: Vec<(i64, i64)>,
    span: Option<(i64, i64)>,
}

impl Playback {
    /// The playout of `reads`, in any order.
    pub fn of(reads: &[Read]) -> Playback {
        let reads: Vec<(i64, u64, i64)> = reads.iter().map(|r| (r.t_ms, r.seq, r.lag_ms)).collect();
        let p = play(&reads, DELAY_MS);
        Playback {
            stalls: p.stalls,
            span: p.span,
        }
    }

    /// When playback started; `None` before a unit.
    pub fn started_ms(&self) -> Option<i64> {
        self.span.map(|(s, _)| s)
    }

    /// Its stalled ms within `[from, to)`: from `due_ms`, when it should
    /// have been playing, until its playback started; then its stalls, and
    /// the time past its last unit's play, where it ran dry.
    pub fn stalled_ms(&self, due_ms: i64, from: i64, to: i64) -> i64 {
        let overlap = |b: i64, e: i64| (e.min(to) - b.max(from)).max(0);
        let Some((start, last)) = self.span else {
            return overlap(due_ms, i64::MAX);
        };
        let stalls: i64 = self.stalls.iter().map(|&(b, d)| overlap(b, b + d)).sum();
        overlap(due_ms, start) + stalls + overlap(last.max(start), i64::MAX)
    }
}

/// A viewer as a step scores it.
#[derive(Clone, Copy, Debug)]
pub struct ViewerInput<'a> {
    pub stream: usize,
    /// When it started joining, in ms from the run's start.
    pub joined_ms: i64,
    pub reads: &'a [Read],
    pub playback: &'a Playback,
}

/// A viewer's delivery in a window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewerScore {
    /// Whether it counts: it started joining at least
    /// [`STARTUP_GRACE_MS`] before the window opened.
    pub counted: bool,
    pub units: u64,
    pub late_units: u64,
    pub stall_ms: i64,
    pub lag_p99_ms: Option<i64>,
}

/// Counted viewers' delivery in a window, pooled over a stream or all.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Delivery {
    pub counted: u32,
    /// The window's length times the counted viewers.
    pub viewer_ms: i64,
    pub stalled_ms: i64,
    pub units: u64,
    pub late_units: u64,
    pub lag_p50_ms: Option<i64>,
    pub lag_p99_ms: Option<i64>,
}

impl Delivery {
    /// The share of the counted viewers' time stalled; `None` without one.
    pub fn stalled_share(&self) -> Option<f64> {
        (self.viewer_ms > 0).then(|| self.stalled_ms as f64 / self.viewer_ms as f64)
    }

    /// The share of the units read late; `None` without one.
    pub fn late_share(&self) -> Option<f64> {
        (self.units > 0).then(|| self.late_units as f64 / self.units as f64)
    }

    /// Both shares at most [`HEALTHY_SHARE`]; false without a counted
    /// viewer.
    pub fn healthy(&self) -> bool {
        self.counted > 0
            && self.stalled_share().is_some_and(|s| s <= HEALTHY_SHARE)
            && self.late_share().unwrap_or(0.0) <= HEALTHY_SHARE
    }

    /// The larger of its two shares, for ranking streams.
    fn badness(&self) -> f64 {
        self.stalled_share()
            .unwrap_or(0.0)
            .max(self.late_share().unwrap_or(0.0))
    }
}

/// A step's window, scored.
#[derive(Clone, Debug, PartialEq)]
pub struct StepScore {
    pub pooled: Delivery,
    /// By stream's place in the profile.
    pub streams: Vec<Delivery>,
    /// The stream with counted viewers whose delivery was worst, ties to
    /// the lower.
    pub worst_stream: Option<usize>,
    /// Healthy pooled and in every stream with a counted viewer.
    pub healthy: bool,
}

/// Scores `viewers` in `window` over a profile of `streams` streams: the
/// step's score, and each viewer's in `viewers`' order.
pub fn score_step(
    viewers: &[ViewerInput],
    streams: usize,
    window: Window,
) -> (StepScore, Vec<ViewerScore>) {
    let mut pooled_lags = Vec::new();
    let mut stream_lags: Vec<Vec<i64>> = vec![Vec::new(); streams];
    let mut pooled = Delivery::default();
    let mut by_stream = vec![Delivery::default(); streams];
    let mut scores = Vec::with_capacity(viewers.len());
    for v in viewers {
        let due_ms = v.joined_ms + STARTUP_GRACE_MS;
        let counted = due_ms <= window.start_ms;
        let mut lags: Vec<i64> = v
            .reads
            .iter()
            .filter(|r| r.t_ms >= window.start_ms && r.t_ms < window.end_ms)
            .map(|r| r.lag_ms)
            .collect();
        lags.sort_unstable();
        let score = ViewerScore {
            counted,
            units: lags.len() as u64,
            late_units: lags.iter().filter(|&&l| l > DELAY_MS).count() as u64,
            stall_ms: v
                .playback
                .stalled_ms(due_ms, window.start_ms, window.end_ms),
            lag_p99_ms: percentile(&lags, 99),
        };
        if counted {
            for d in [Some(&mut pooled), by_stream.get_mut(v.stream)]
                .into_iter()
                .flatten()
            {
                d.counted += 1;
                d.viewer_ms += window.len_ms();
                d.stalled_ms += score.stall_ms;
                d.units += score.units;
                d.late_units += score.late_units;
            }
            pooled_lags.extend_from_slice(&lags);
            if let Some(s) = stream_lags.get_mut(v.stream) {
                s.extend_from_slice(&lags);
            }
        }
        scores.push(score);
    }
    for (d, lags) in std::iter::once((&mut pooled, &mut pooled_lags))
        .chain(by_stream.iter_mut().zip(&mut stream_lags))
    {
        lags.sort_unstable();
        d.lag_p50_ms = percentile(lags, 50);
        d.lag_p99_ms = percentile(lags, 99);
    }
    let mut worst: Option<usize> = None;
    for (i, d) in by_stream.iter().enumerate() {
        if d.counted > 0
            && worst
                .and_then(|w| by_stream.get(w))
                .is_none_or(|w| d.badness() > w.badness())
        {
            worst = Some(i);
        }
    }
    let healthy = pooled.healthy() && by_stream.iter().all(|d| d.counted == 0 || d.healthy());
    (
        StepScore {
            pooled,
            streams: by_stream,
            worst_stream: worst,
            healthy,
        },
        scores,
    )
}

/// Why the ramp stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Two unhealthy steps in a row.
    Unhealthy,
    /// The load generator's CPU passed [`LOADGEN_BUSY`] of its CPUs.
    Loadgen,
    /// The ramp held its most viewers.
    MaxViewers,
    /// Its next step would have ended past the run's deadline.
    Deadline,
}

/// Decides, step by step, when the ramp stops.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stopper {
    unhealthy: u32,
}

impl Stopper {
    /// After a step: `healthy` its score's, `loadgen_cpu` the load
    /// generator's mean CPU in cores over its window of `loadgen_cpus`.
    pub fn after(
        &mut self,
        healthy: bool,
        loadgen_cpu: Option<f64>,
        loadgen_cpus: u32,
    ) -> Option<Stop> {
        if loadgen_cpu.is_some_and(|c| c > LOADGEN_BUSY * f64::from(loadgen_cpus)) {
            return Some(Stop::Loadgen);
        }
        self.unhealthy = if healthy { 0 } else { self.unhealthy + 1 };
        (self.unhealthy >= 2).then_some(Stop::Unhealthy)
    }
}

/// A step as the knee and bound read it: its health and its window's
/// relay readings.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StepReading {
    pub index: u32,
    pub healthy: bool,
    pub relay_cpu: Option<f64>,
    pub relay_thread_max_cpu: Option<f64>,
}

/// The ramp's knee: its last healthy step.
pub fn knee(steps: &[StepReading]) -> Option<StepReading> {
    steps.iter().rev().find(|s| s.healthy).copied()
}

/// What ended the ramp past its knee, as the run's row names it: the stop,
/// and for an unhealthy one the relay's CPU in the first unhealthy step
/// after the knee, on a host of `relay_cpus`.
pub fn bound(stop: Stop, steps: &[StepReading], relay_cpus: Option<u32>) -> &'static str {
    match stop {
        Stop::Loadgen => "loadgen",
        Stop::MaxViewers => "max_viewers",
        Stop::Deadline => "deadline",
        Stop::Unhealthy => {
            let after = knee(steps).map_or(0, |k| k.index + 1);
            let broke = steps.iter().find(|s| s.index >= after && !s.healthy);
            let cpu_bound = broke.is_some_and(|s| {
                s.relay_thread_max_cpu.is_some_and(|c| c >= THREAD_BOUND)
                    || s.relay_cpu
                        .zip(relay_cpus)
                        .is_some_and(|(c, n)| c >= THREAD_BOUND * f64::from(n))
            });
            if cpu_bound { "cpu" } else { "other" }
        }
    }
}

/// The mean of the values present; `None` without one.
pub fn mean(values: impl IntoIterator<Item = Option<f64>>) -> Option<f64> {
    let (sum, n) = values
        .into_iter()
        .flatten()
        .fold((0.0, 0u32), |(s, n), v| (s + v, n + 1));
    (n > 0).then(|| sum / f64::from(n))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// A viewer reading a 30 fps stream published from `from` until it
    /// reads past `to`, each unit `lag` after its publish, those published
    /// in `held` held until its end.
    fn reads(from: i64, to: i64, lag: i64, held: Option<(i64, i64)>) -> Vec<Read> {
        (0..)
            .map(|i| from - lag + i * 33)
            .take_while(|p| p + lag < to)
            .enumerate()
            .map(|(i, p)| {
                let t_ms = match held {
                    Some((a, b)) if p >= a && p < b => b + lag,
                    _ => p + lag,
                };
                Read {
                    t_ms,
                    seq: i as u64,
                    lag_ms: t_ms - p,
                }
            })
            .collect()
    }

    /// A viewer of `stream` that started joining at 1 s.
    fn input<'a>(stream: usize, reads: &'a [Read], playback: &'a Playback) -> ViewerInput<'a> {
        ViewerInput {
            stream,
            joined_ms: 1_000,
            reads,
            playback,
        }
    }

    const WINDOW: Window = Window {
        start_ms: 15_000,
        end_ms: 30_000,
    };

    #[test]
    fn steps_start_the_profiles_viewers_in_their_first_thirds() {
        let p = Profile::parse("6M:3,3M:1,1M=5").unwrap();
        let mut s = Schedule::new(
            &p,
            RampConfig {
                seed: 7,
                ..RampConfig::default()
            },
        );
        let first = s.step().unwrap();
        assert_eq!(first.joins.len(), 15);
        assert_eq!(first.joins.iter().filter(|j| j.stream == 2).count(), 5);
        assert_eq!(
            first.window,
            Window {
                start_ms: 15_000,
                end_ms: 30_000
            }
        );
        let mut viewers = 15;
        let mut weighted = 10u32;
        let mut ats = std::collections::BTreeSet::new();
        for step in std::iter::once(first).chain((0..20).map(|_| s.step().unwrap())) {
            assert!(
                step.joins
                    .iter()
                    .all(|j| j.at_ms >= step.start_ms && j.at_ms < step.start_ms + 10_000)
            );
            assert!(step.joins.windows(2).all(|w| w[0].at_ms <= w[1].at_ms));
            ats.extend(step.joins.iter().map(|j| j.at_ms % 100));
            if step.index > 0 {
                let grew = MIN_STEP_VIEWERS.max(weighted.div_ceil(10));
                assert_eq!(step.joins.len() as u32, grew);
                assert!(step.joins.iter().all(|j| j.stream != 2));
                weighted += grew;
                viewers += grew;
            }
            assert_eq!(step.viewers, viewers);
            assert_eq!(
                step.joins.first().map(|j| j.viewer),
                Some(step.viewers - step.joins.len() as u32)
            );
        }
        // Joins fall anywhere in a 100 ms tick, never on its grid alone.
        assert!(ats.len() > 50);
    }

    #[test]
    fn the_ramp_stops_at_its_most_viewers() {
        let p = Profile::parse("6M:1,1M=5").unwrap();
        let mut s = Schedule::new(
            &p,
            RampConfig {
                max_viewers: 32,
                ..RampConfig::default()
            },
        );
        let counts: Vec<usize> = std::iter::from_fn(|| s.step())
            .map(|st| st.joins.len())
            .collect();
        assert_eq!(counts, vec![15, 10, 7]);
    }

    #[test]
    fn a_viewer_whose_lags_stay_under_the_delay_is_healthy() {
        let r = reads(2_000, 30_000, 400, None);
        let pb = Playback::of(&r);
        let (step, viewers) = score_step(&[input(0, &r, &pb)], 1, WINDOW);
        assert!(viewers[0].counted);
        assert_eq!(viewers[0].stall_ms, 0);
        assert_eq!(viewers[0].late_units, 0);
        assert!(step.healthy);
        assert_eq!(step.pooled.stalled_share(), Some(0.0));
        assert_eq!(step.pooled.lag_p99_ms, Some(400));
    }

    #[test]
    fn units_held_past_the_delay_stall() {
        let r = reads(2_000, 30_000, 400, Some((20_000, 22_000)));
        let pb = Playback::of(&r);
        let (step, viewers) = score_step(&[input(0, &r, &pb)], 1, WINDOW);
        // The units published from 20 s arrive at 22.4 s: playback stalls
        // from about 21.25 s, when the first of them was due to play.
        assert!(
            (1_100..=1_200).contains(&viewers[0].stall_ms),
            "{:?}",
            viewers[0]
        );
        assert!(!step.healthy);
        // Running dry to the window's end stalls through it.
        let dry = reads(2_000, 18_000, 400, None);
        let pb = Playback::of(&dry);
        let (_, v) = score_step(&[input(0, &dry, &pb)], 1, WINDOW);
        assert!(v[0].stall_ms > 10_000, "{:?}", v[0]);
    }

    #[test]
    fn late_units_count_past_the_delay() {
        let r = reads(2_000, 30_000, DELAY_MS + 100, None);
        let pb = Playback::of(&r);
        let (step, viewers) = score_step(&[input(0, &r, &pb)], 1, WINDOW);
        assert_eq!(viewers[0].late_units, viewers[0].units);
        assert_eq!(step.pooled.late_share(), Some(1.0));
        assert!(!step.healthy);
    }

    #[test]
    fn viewers_joining_within_the_grace_of_the_window_dont_count() {
        let r = reads(14_000, 30_000, 400, None);
        let pb = Playback::of(&r);
        let late = ViewerInput {
            joined_ms: WINDOW.start_ms - STARTUP_GRACE_MS + 1,
            ..input(0, &r, &pb)
        };
        let (step, viewers) = score_step(&[late], 1, WINDOW);
        assert!(!viewers[0].counted);
        assert_eq!(step.pooled.counted, 0);
        assert!(
            !step.healthy,
            "a step without a counted viewer is unhealthy"
        );
        let on_time = ViewerInput {
            joined_ms: WINDOW.start_ms - STARTUP_GRACE_MS,
            ..late
        };
        let (_, viewers) = score_step(&[on_time], 1, WINDOW);
        assert!(viewers[0].counted);
    }

    #[test]
    fn a_counted_viewer_not_yet_playing_stalls_from_its_grace_on() {
        // Never played: stalled through the window, and the step with it.
        let pb = Playback::of(&[]);
        let (step, viewers) = score_step(&[input(0, &[], &pb)], 1, WINDOW);
        assert!(viewers[0].counted);
        assert_eq!(viewers[0].stall_ms, WINDOW.len_ms());
        assert_eq!(step.pooled.stalled_share(), Some(1.0));
        assert!(!step.healthy);
        // Playing from after the window opened: stalled until then.
        let r = reads(16_950, 30_000, 400, None);
        let pb = Playback::of(&r);
        let start = pb.started_ms().unwrap();
        let (_, viewers) = score_step(&[input(0, &r, &pb)], 1, WINDOW);
        assert_eq!(viewers[0].stall_ms, start - WINDOW.start_ms);
        // Due within the window: stalled from its due time alone.
        let due = 1_000 + STARTUP_GRACE_MS;
        assert_eq!(
            pb.stalled_ms(due, 0, WINDOW.start_ms),
            WINDOW.start_ms - due
        );
    }

    #[test]
    fn one_stalled_stream_fails_the_step_its_pool_passes() {
        let good = reads(2_000, 30_000, 400, None);
        let good_pb = Playback::of(&good);
        let bad = reads(2_000, 30_000, 400, Some((20_000, 22_000)));
        let bad_pb = Playback::of(&bad);
        let mut viewers: Vec<ViewerInput> = (0..400).map(|_| input(0, &good, &good_pb)).collect();
        viewers.push(input(1, &bad, &bad_pb));
        let (step, _) = score_step(&viewers, 2, WINDOW);
        assert!(step.pooled.healthy(), "{:?}", step.pooled);
        assert!(!step.streams[1].healthy());
        assert_eq!(step.worst_stream, Some(1));
        assert!(!step.healthy);
    }

    #[test]
    fn two_unhealthy_steps_or_a_busy_load_generator_stop_the_ramp() {
        let mut s = Stopper::default();
        assert_eq!(s.after(false, Some(1.0), 8), None);
        assert_eq!(s.after(true, Some(1.0), 8), None);
        assert_eq!(s.after(false, None, 8), None);
        assert_eq!(s.after(false, None, 8), Some(Stop::Unhealthy));
        assert_eq!(
            Stopper::default().after(true, Some(6.9), 8),
            Some(Stop::Loadgen)
        );
    }

    #[test]
    fn the_knee_is_the_last_healthy_step_and_the_next_says_the_bound() {
        let step = |index, healthy, thread| StepReading {
            index,
            healthy,
            relay_cpu: Some(1.0),
            relay_thread_max_cpu: Some(thread),
        };
        let steps = [
            step(0, true, 0.3),
            step(1, false, 0.5),
            step(2, true, 0.6),
            step(3, false, 0.95),
            step(4, false, 0.97),
        ];
        assert_eq!(knee(&steps).map(|k| k.index), Some(2));
        assert_eq!(bound(Stop::Unhealthy, &steps, Some(4)), "cpu");
        let cool = [step(0, true, 0.3), step(1, false, 0.4), step(2, false, 0.4)];
        assert_eq!(bound(Stop::Unhealthy, &cool, Some(4)), "other");
        assert_eq!(bound(Stop::Loadgen, &cool, Some(4)), "loadgen");
        assert_eq!(bound(Stop::MaxViewers, &cool, None), "max_viewers");
        assert_eq!(bound(Stop::Deadline, &cool, None), "deadline");
        assert_eq!(knee(&[step(0, false, 0.1)]), None);
    }

    #[test]
    fn means_skip_missing_values() {
        assert_eq!(mean([Some(1.0), None, Some(3.0)]), Some(2.0));
        assert_eq!(mean([None]), None);
    }
}
