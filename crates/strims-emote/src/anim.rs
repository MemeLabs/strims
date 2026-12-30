// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Animations at a time. Each takes its own phase from the time since the
//! emote appeared, so stacked ones need no common period.

use crate::image::Image;
use crate::style::{Animation, Computed, Style, Track, Value};
use crate::value::{Picture, Timing};

/// Milliseconds since the emote appeared.
pub type Ms = f64;

/// Where an animation is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// It shows nothing until this time.
    Before(Ms),
    /// The progress through the keyframes, from 0 to 1; whether they run
    /// backwards; the milliseconds from one end to the other; and when it
    /// ends.
    Active {
        progress: f64,
        reversed: bool,
        duration: Ms,
        end: Ms,
    },
    /// Holding where it ended.
    Held {
        progress: f64,
    },
    Over,
}

fn phase(a: &Animation, t: Ms) -> Phase {
    let (delay, duration, count) = (
        f64::from(a.delay),
        f64::from(a.duration),
        f64::from(a.count),
    );
    // A paused animation stays where it started.
    let local = if a.running { t - delay } else { -delay };
    let place = |turn: f64, part: f64| {
        let reversed =
            a.direction.reverse != (a.direction.alternate && turn.rem_euclid(2.0) >= 1.0);
        (if reversed { 1.0 - part } else { part }, reversed)
    };
    if local < 0.0 {
        return match a.fill.before {
            true => Phase::Held {
                progress: place(0.0, 0.0).0,
            },
            false => Phase::Before(delay),
        };
    }
    let end = duration * count;
    if duration <= 0.0 || local >= end {
        let last = if count.is_finite() { count } else { 1.0 };
        let turn = (last.ceil() - 1.0).max(0.0);
        return match a.fill.after {
            true => Phase::Held {
                progress: place(turn, last - turn).0,
            },
            false => Phase::Over,
        };
    }
    let turns = local / duration;
    let (progress, reversed) = place(turns.floor(), turns.fract());
    Phase::Active {
        progress,
        reversed,
        duration,
        end: delay + end,
    }
}

/// The stops either side of `progress`, and the way between them eased.
fn between(track: &Track, progress: f64) -> Option<(usize, f32, f32)> {
    let progress = progress as f32;
    let next = track
        .stops
        .iter()
        .position(|(at, ..)| *at > progress)
        .unwrap_or(track.stops.len())
        .max(1);
    let next = next.min(track.stops.len().checked_sub(1)?);
    let (from, timing, _) = track.stops.get(next.checked_sub(1)?)?;
    let (to, ..) = track.stops.get(next)?;
    let raw = ((progress - from) / (to - from)).clamp(0.0, 1.0);
    Some((next, raw, timing.at(raw)))
}

impl Computed {
    /// The style at `t`. Animations that change pixels, and not only where
    /// or how strongly they show, are taken at `coarse`.
    pub fn at(&self, t: Ms, coarse: Ms) -> Style {
        let mut style = self.style.clone();
        for a in &self.animations {
            // One that has ended is where it ended.
            let ended = !matches!(phase(a, t), Phase::Active { .. } | Phase::Before(_));
            let time = if ended || a.tracks.iter().all(|t| t.prop.moves()) {
                t
            } else {
                coarse
            };
            let progress = match phase(a, time) {
                Phase::Active { progress, .. } | Phase::Held { progress } => progress,
                _ => continue,
            };
            for track in &a.tracks {
                let Some((next, _, eased)) = between(track, progress) else {
                    continue;
                };
                let value = |i: usize| match track.stops.get(i) {
                    Some((_, _, Some(value))) => value.clone(),
                    _ => self.style.get(track.prop),
                };
                style.set(value(next - 1).lerp(&value(next), eased));
            }
        }
        style
    }

    /// Whether a transform or an inset is moving the box at `t`.
    pub fn moving(&self, t: Ms) -> bool {
        self.animations.iter().any(|a| {
            matches!(phase(a, t), Phase::Active { .. })
                && a.tracks.iter().any(|t| {
                    t.prop.moves()
                        && !matches!(
                            t.prop,
                            crate::style::Prop::Opacity | crate::style::Prop::Visibility
                        )
                })
        })
    }

    /// Whether it ever shows an animated image.
    pub fn has_film(&self) -> bool {
        let shows = |list: &[Picture]| list.iter().any(|p| images(p).any(Image::is_animated));
        shows(&self.style.background_image)
            || shows(&self.style.mask_image)
            || self
                .animations
                .iter()
                .flat_map(|a| &a.tracks)
                .flat_map(|t| &t.stops)
                .any(|(.., value)| match value {
                    Some(Value::BackgroundImage(list) | Value::MaskImage(list)) => shows(list),
                    _ => false,
                })
    }

    /// When an image showing at `t` next shows another frame.
    pub fn next_frame(&self, t: Ms, coarse: Ms) -> Option<Ms> {
        if !self.has_film() {
            return None;
        }
        let style = self.at(t, coarse);
        style
            .background_image
            .iter()
            .chain(&style.mask_image)
            .flat_map(images)
            .filter_map(|i| i.next_change(coarse))
            .min_by(f64::total_cmp)
    }

    /// When the style may next differ from what it is at `t`: `t` itself if
    /// it changes all the time, none if it never will.
    pub fn next_change(&self, t: Ms) -> Option<Ms> {
        self.animations
            .iter()
            .filter(|a| a.running && !a.tracks.is_empty())
            .filter_map(|a| next_change(a, t))
            .min_by(f64::total_cmp)
    }
}

fn images(picture: &Picture) -> impl Iterator<Item = &Image> {
    match picture {
        Picture::Images(set) => Some(set.images()),
        _ => None,
    }
    .into_iter()
    .flatten()
}

fn next_change(a: &Animation, t: Ms) -> Option<Ms> {
    let (progress, reversed, duration, end) = match phase(a, t) {
        Phase::Before(start) => return Some(start),
        Phase::Active {
            progress,
            reversed,
            duration,
            end,
        } => (progress, reversed, duration, end),
        // With a backwards fill it is held until it starts.
        Phase::Held { .. } if t < f64::from(a.delay) => return Some(a.delay.into()),
        Phase::Held { .. } | Phase::Over => return None,
    };
    let mut wait = duration;
    for track in &a.tracks {
        let (next, raw, _) = between(track, progress)?;
        let ((from, timing, start), (to, _, stop)) =
            (track.stops.get(next - 1)?, track.stops.get(next)?);
        // The way through the keyframes to the next change.
        let left = |raw_to: f32| f64::from((raw_to - raw).abs() * (to - from));
        let way = if start == stop {
            left(if reversed { 0.0 } else { 1.0 })
        } else if let Timing::Steps { count, .. } = timing {
            let step = raw * count;
            left(
                if reversed {
                    (step.ceil() - 1.0).max(0.0)
                } else {
                    (step.floor() + 1.0).min(*count)
                } / count,
            )
        } else {
            0.0
        };
        wait = wait.min(way * duration);
    }
    Some((t + wait).min(end))
}

#[cfg(test)]
#[path = "anim_test.rs"]
mod tests;
