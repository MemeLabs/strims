// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The meter's program: a pure function of one reading's [`Inputs`], in f64
//! IEEE + − × ÷ and compares with [`strims_base::math`]'s log₂, so every
//! target reads the same bits. It is the algorithm of the docstring of
//! `hack/looped-meter/write_weights2.py` in exact arithmetic, without its
//! net's chords, gates and ramps: `algorithm()` in
//! `hack/looped-meter/tests/test_write_weights2.py` is its reference. Rates
//! are log₂ of bytes per second throughout.
//!
//! 1. **Each link bounds the uplink from below and above**, `lo` and `hi`,
//!    from its two latest reported units. A unit's rate is its bytes past its
//!    first frame over the neighbour's span from its first read to its last
//!    (one clock, so its offset cancels). The uplink is at least the faster
//!    unit's rate, `lo`: a stall, a window or other links' frames between the
//!    unit's own only lengthen a span. It is at most `E`, the rate over both
//!    units over the link's share of the bytes pushed in the last second:
//!    while the link's units drained, the uplink drained them and, where the
//!    node's writes interleave, the other links' of the same bursts. `hi` is
//!    the larger of `lo` and `E`. A link drops out that took no push in the
//!    last second, has no unit that counts, has a released one (its frames
//!    waited at the neighbour for a lost one, whose stall is on the link's
//!    spans), or whose `hi` is under a copy's rate (its downlink holds it) or
//!    under `dl` over `UNDER` (the uplink carried more than the link says
//!    it could).
//! 2. **The level** is the top of where those bounds agree. At a level m the
//!    balance is the share of the bytes on links whose `lo` is over m less
//!    the share on links whose `hi` is under m, each counted in full a
//!    `RAMP` past its bound, so it falls as m rises. The level is where it
//!    comes to −`YIELD`: links that bound it to one side move it, so it is
//!    a byte-weighted median of all the bounds taken at its upper end. `U`,
//!    the uplink the units read, is the level less `RAMP·YIELD`, by which a
//!    lone link's level stands over its bound.
//! 3. **What `U` is believed up to, and down to.** Up to a cap: before the
//!    budget's first cut `EXPLORE` times what the node carried (the larger
//!    of its last 2 s' and 10 s' bytes a second), so the budget grows until
//!    the units or a queue stop it, and after it `PLAUSIBLE` times the
//!    hold. The **hold** is the budget's memory: the copies the policy keeps
//!    are what the readings paid for, and (copies + ½)·copy rate/`UTIL`
//!    reads back as exactly those copies. Past the cap, or after the cut with
//!    links of `AGREE` of the bytes or fewer having their `hi` within it,
//!    or where no link counts, the reading is the cap before the cut and the
//!    hold after it. Whichever it is, the hold is its floor, but for a `U`
//!    within the cap with links of over `AGREE` of the bytes under the hold.
//!    Of a `U` past the cap the units say only that a burst drained that
//!    fast, one a shaper's bucket passed or links' bursts that left whole
//!    one after another, so nothing is read under the hold there: a budget
//!    cut on it would carry smaller bursts, and read fewer again.
//! 4. **A standing queue on the uplink** reads `dl`, the bytes the links took
//!    over 1.9 s less the rise of what their transports hold unsent. It
//!    takes three tests: the transports had unsent bytes at the end of each
//!    of the last ten 100 ms bins; every sensor's latest round trip stood
//!    at least `THETA` above its base; and the units drained at what the
//!    uplink delivers, `U` at most `SATURATED` times `dl`, or no link
//!    counting, or links of 1 − `AGREE` of the bytes with their `lo` within
//!    `SATURATED` of `dl` either way, or of `UNDER` times a copy's rate where
//!    that is more. A sensor is a link with a base and a fresh echo: the
//!    quiet ones (no push in the last second), whose probes ride behind no
//!    burst of their own, else, without one, any. Without a sensor the other
//!    two tests decide.
//!
//! Otherwise the reading is the larger of `dl` and what 3. reads.
//!
//! What it assumes: the node's bursts go to its links at once and their
//! frames interleave (or leave one link after another, where `E` still
//! reads the last one), the uplink is busy from a burst's first frame to
//! its last, and a unit's first read is a whole frame (a byte stream's is a
//! segment, so a whole unit reads 0.14 octaves low). k links' equal bursts
//! that leave whole one after another read k times the uplink, capped as in
//! 3., and are not told from k times as fast an uplink's interleaved ones.
//!
//! # A neighbour that lies
//!
//! A link's reported units reach the program as its two units' bytes and
//! read spans alone, the spans held to `SPAN` and then both to the ranges
//! they are read in. A unit of more bytes than `RATE_MAX` reads in its
//! span doesn't count. They reach the reading only through that link's
//! bounds, in the level's balance and the shares of 3. and 4., weighted by
//! the bytes the node took for it. A lying link of a share w of the counted
//! links' bytes moves the level at the furthest down to where the others'
//! part of the balance is w − `YIELD`, or up to where it is −w − `YIELD`,
//! and never under the least `hi` that 1. counts.
//!
//! - **3., and a queue's band,** go by shares. With w at most `AGREE` it
//!   neither brings what 3. reads under the hold where none of the others'
//!   `hi` is, nor raises it off the hold after the cut where all of theirs
//!   are past the cap, nor makes a band where none of their `lo` is in it,
//!   nor breaks one where all of theirs are; where the others are split on
//!   one of these, it can decide it. With more it can raise the reading to
//!   the cap and bring it down to `dl`.
//! - **A queue read by the level** (4.: `U` at most `SATURATED` times `dl`)
//!   has no such bar. Let o be the others' part of the balance at the level
//!   where `U` is `SATURATED` times `dl`. While the transports are
//!   backlogged for the second and no sensor is low, a low claim, its `hi`
//!   a `RAMP` under that level or lower but counted, makes the reading `dl`,
//!   under the hold or not, where o is at most w − `YIELD`. Links whose
//!   bursts interleave on an uplink with room have their `lo` under that
//!   level and their `hi` over it, where o is 0 and a w over `YIELD` is
//!   enough; ones whose bursts leave whole have both over it, where o is
//!   1 − w and takes a w over a half. A high claim unmakes such a queue
//!   where o is over −w − `YIELD`, unless it is in the band too. Without the
//!   backlog, or with a sensor low, the units make no queue.

use strims_base::math::log2;

use crate::looped_meter::lg;

/// A unit's first frame, which the neighbour has read by its first read: a
/// chunk (4096) with its frame overhead (120) and the unit's signature (96).
const FIRST: f64 = 4312.0;
/// The budget's utilisation: a reading R pays for ⌊UTIL·R / copy rate⌋
/// copies.
const UTIL: f64 = 0.7;
/// A unit counts once this many bytes follow its first frame.
const UNIT_MIN: f64 = 1024.0;
/// A unit read faster than this many B/s past its first frame was not timed
/// by the uplink: its frames waited for an earlier one (in-order delivery),
/// or its span is under the read clock's resolution. The next power of two
/// over the fastest an access shaper in the sims lets bytes through, a
/// cable bucket's 100 Mbit/s.
const RATE_MAX: f64 = 16_777_216.0;
/// One read this many s sooner than that was released by the end of a
/// stall, and its link drops out ...
const RELEASE: f64 = 5e-4;
/// ... from the middle of a ramp this wide.
const RELEASE_RAMP: f64 = 1e-4;
/// A link's upper bound this many times under what the node delivered is a
/// stall's or a lie: the uplink carried more. What `E` may read under the
/// uplink by its own error.
const UNDER: f64 = 1.25;
/// What a link's read spans are held to, in seconds ...
const SPAN: (f64, f64) = (-1.0, 4.0);
/// ... and the bytes past its first frame and the span a unit that counts is
/// read in.
const UNIT_BYTES: (f64, f64) = (1024.0, 65_536.0);
const UNIT_SPAN: (f64, f64) = (1.0 / 4096.0, 2.0);
/// The sum of the net's six search steps, octaves: half of its range.
const START: f64 = 1.25 + 0.625 + 0.3125 + 0.156_25 + 0.078_125 + 0.039_062_5;
/// The level's range ends this many octaves over the cap ...
const TOP: f64 = 0.4;
/// ... and begins this many under it.
const FOOT: f64 = 2.0 * START - TOP;
/// A bound's octaves past the level over which it comes to count in full.
const RAMP: f64 = 0.25;
/// The most links a reading carries: the busiest over the last 2 s.
pub const LINKS: usize = 24;
/// The share of the bytes whose upper bounds the level stands past: less
/// than one link's of as many as a reading carries that took equal parts.
const YIELD: f64 = 1.0 / (LINKS as f64 + 1.0);
/// The share of the bytes over which links move the reading off the hold: a
/// third, so that one link of three that lies or stalls isn't enough.
const AGREE: f64 = 1.0 / 3.0;
/// A standing queue: every sensor's latest round trip this far above its
/// base, in seconds.
const THETA: f64 = 0.010;
/// A sensor's echo is at most this old (its age and the link's base round
/// trip together) on a quiet link ...
const QUIET_AGE: f64 = 1.5;
/// ... and on any link, where no quiet one has one.
const FRESH_AGE: f64 = 1.0;
/// A standing queue drains every unit at what the uplink delivers: a level
/// past this many times dl says the uplink had room, and links that drain
/// within it of dl either way say that they did.
const SATURATED: f64 = 2.0;
/// Before the first cut, U is believed up to this many times what the node
/// carried ...
const EXPLORE: f64 = 4.0;
/// ... and after it up to this many times the hold: twice for a step of the
/// uplink up to twice its rate, and a quarter more for the hold's rounding
/// down to whole copies.
const PLAUSIBLE: f64 = 2.5;
/// The bins a queue's unsent test covers, 100 ms each, the latest first.
pub const QUEUE_BINS: usize = 10;
/// The seconds dl spans (bins 0-18), and the range of it that is read.
const DL_SPAN: f64 = 1.9;
const DL: (f64, f64) = (1024.0, 33_554_432.0);
/// The most copies the hold counts.
const HOLD_COPIES: f64 = 64.0;

/// A reported unit: its bytes and the neighbour's span from its first read
/// to its last, in seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Unit {
    pub bytes: f64,
    pub read_span: f64,
}

/// What a reading holds of one link.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Link {
    /// The bytes it took of pushed units in the last second.
    pub push_1s: f64,
    /// The path's latest round trip, its base (0 before its first echo) and
    /// the latest echo's age, in seconds.
    pub rtt: f64,
    pub base: f64,
    pub echo_age: f64,
    /// Its two latest reported units, the latest first (0 bytes of none).
    pub units: [Unit; 2],
}

/// What a reading reads. Sizes in bytes; bins are 100 ms, the latest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inputs {
    /// The copies the policy keeps and a copy's rate, B/s.
    pub copies: f64,
    pub copy_rate: f64,
    /// The links present.
    pub present: f64,
    /// The budget was lowered at least once.
    pub cut: bool,
    /// The bytes every link took of pushed units in the last second, and
    /// those of every class over the last 2 and 10 s.
    pub push_1s: f64,
    pub taken_2s: f64,
    pub taken_10s: f64,
    /// Bin 19's bytes taken, and the unsent bytes at the end of bin 0 and of
    /// bin 19: dl is the 1.9 s of bins 0-18.
    pub taken_oldest: f64,
    pub unsent_newest: f64,
    pub unsent_oldest: f64,
    /// The links with unsent bytes at the end of each of the last bins.
    pub unsent_links: [f64; QUEUE_BINS],
    /// The links, of which the first [`LINKS`] are read.
    pub links: Vec<Link>,
}

/// What a reading made of its inputs, in log₂ of bytes per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trace {
    /// The reading.
    pub reading: f64,
    /// What the node delivered over 1.9 s.
    pub dl: f64,
    /// The copies' capacity.
    pub hold: f64,
    /// What `U` is believed up to.
    pub cap: f64,
    /// `U`, the uplink the units read; none where no link counts.
    pub level: Option<f64>,
    /// What 3. reads, at least the hold unless `U` fell under it.
    pub estimate: f64,
    /// 4.: a standing queue.
    pub queue: bool,
}

/// A link that counts: its bounds and its bytes in the last second.
#[derive(Clone, Copy, Debug, Default)]
struct Bounds {
    lo: f64,
    hi: f64,
    bytes: f64,
}

/// The reading of `inputs`, log₂ of the uplink's bytes per second.
pub fn read(inputs: &Inputs) -> f64 {
    trace(inputs).reading
}

/// The reading of `inputs` and what it made of them.
pub fn trace(inputs: &Inputs) -> Trace {
    let dl = (inputs.taken_2s - inputs.taken_oldest - inputs.unsent_newest + inputs.unsent_oldest)
        / DL_SPAN;
    let dl = log2(dl.clamp(DL.0, DL.1));
    let copy = lg(inputs.copy_rate);
    let copies = inputs.copies.min(inputs.present).min(HOLD_COPIES);
    let hold = log2(copies + 0.5) + copy - log2(UTIL);
    let carried = (lg(inputs.taken_2s) - 1.0).max(lg(inputs.taken_10s) - log2(10.0));
    let plausible = hold + log2(PLAUSIBLE);
    let cap = if inputs.cut {
        plausible
    } else {
        carried + log2(EXPLORE)
    };

    let links = inputs.links.get(..LINKS).unwrap_or(&inputs.links);
    let floor = copy.max(dl - log2(UNDER));
    let mut counted = [Bounds::default(); LINKS];
    let mut n = 0;
    for (slot, b) in counted.iter_mut().zip(
        links
            .iter()
            .filter_map(|l| bounds(l, inputs.push_1s, floor)),
    ) {
        *slot = b;
        n += 1;
    }
    let counted = counted.get(..n).unwrap_or_default();
    let level = (!counted.is_empty()).then(|| level(counted, cap - FOOT, cap + TOP) - RAMP * YIELD);

    let band = floor + log2(UNDER / SATURATED)..=floor + log2(UNDER * SATURATED);
    let drained = level.is_none_or(|u| u <= dl + log2(SATURATED))
        || share(counted, |b| band.contains(&b.lo)) >= 1.0 - AGREE - 1e-9;
    let queue = backlogged(inputs) && !low_sensor(links) && drained;

    let near = !inputs.cut || share(counted, |b| b.hi < plausible) > AGREE;
    let fell = share(counted, |b| b.hi < hold) > AGREE;
    let estimate = match level.filter(|&u| u <= cap && near) {
        Some(u) if fell => u,
        Some(u) => u.max(hold),
        None => (if inputs.cut { hold } else { cap }).max(hold),
    };
    Trace {
        reading: if queue { dl } else { dl.max(estimate) },
        dl,
        hold,
        cap,
        level,
        estimate,
        queue,
    }
}

/// Whether some link had unsent bytes at the end of each of the last bins.
fn backlogged(inputs: &Inputs) -> bool {
    inputs.unsent_links.iter().all(|&links| links >= 1.0)
}

/// Whether some sensor's latest round trip stood under [`THETA`] above its
/// base.
fn low_sensor(links: &[Link]) -> bool {
    let based = || links.iter().filter(|l| l.base > 0.0);
    let aged = |l: &Link| l.echo_age + l.base;
    let quiet = |l: &Link| l.push_1s == 0.0 && aged(l) <= QUIET_AGE;
    let some_quiet = based().any(quiet);
    based()
        .filter(|&l| {
            if some_quiet {
                quiet(l)
            } else {
                aged(l) <= FRESH_AGE
            }
        })
        .any(|l| l.rtt - l.base < THETA)
}

/// A link's bounds (1.), or `None` where it drops out; `floor` is the least
/// its `hi` counts at.
fn bounds(l: &Link, push: f64, floor: f64) -> Option<Bounds> {
    if l.push_1s == 0.0 {
        return None;
    }
    let (mut lo, mut bytes, mut span) = (f64::NEG_INFINITY, 0.0, 0.0);
    let mut counts = false;
    for u in &l.units {
        let b = u.bytes - FIRST;
        let s = u.read_span.clamp(SPAN.0, SPAN.1);
        if b / RATE_MAX - s >= RELEASE + RELEASE_RAMP / 2.0 {
            return None;
        }
        if b >= UNIT_MIN && s >= b / RATE_MAX {
            let b = b.clamp(UNIT_BYTES.0, UNIT_BYTES.1);
            let s = s.clamp(UNIT_SPAN.0, UNIT_SPAN.1);
            lo = lo.max(log2(b / s));
            bytes += b;
            span += s;
            counts = true;
        }
    }
    if !counts {
        return None;
    }
    let e = log2(bytes / span * (1.0 + push) / (1.0 + l.push_1s));
    let hi = lo.max(e);
    (hi >= floor).then_some(Bounds {
        lo,
        hi,
        bytes: l.push_1s,
    })
}

/// The bytes of `counted`.
fn bytes(counted: &[Bounds]) -> f64 {
    counted.iter().map(|b| b.bytes).sum()
}

/// The share of the bytes on links that `is` true of; 0 of none.
fn share(counted: &[Bounds], is: impl Fn(&Bounds) -> bool) -> f64 {
    let all = bytes(counted);
    let of: f64 = counted.iter().filter(|b| is(b)).map(|b| b.bytes).sum();
    if all > 0.0 { of / all } else { 0.0 }
}

/// What counts of a bound that a level is `by` octaves past: none at 0, all
/// of it at a [`RAMP`], and linear between.
fn ramp(by: f64) -> f64 {
    (by / RAMP).clamp(0.0, 1.0)
}

/// The m in [`lowest`, `highest`] where the balance comes to −[`YIELD`]: the
/// least that has it at or under −`YIELD`, or `highest` where none does.
/// The balance is linear between the bounds' [`RAMP`]s' ends, so the root is
/// on the segment between the last of them that it is over −`YIELD` at and
/// the next.
fn level(counted: &[Bounds], lowest: f64, highest: f64) -> f64 {
    let total = bytes(counted);
    let mut knots = [0.0; 4 * LINKS];
    let ends = counted
        .iter()
        .flat_map(|b| [b.lo - RAMP, b.lo, b.hi, b.hi + RAMP]);
    let mut n = 0;
    for (slot, k) in knots.iter_mut().zip(ends) {
        *slot = k;
        n += 1;
    }
    let knots = knots.get_mut(..n).unwrap_or_default();
    knots.sort_unstable_by(f64::total_cmp);
    // A bound's share is read from its own ends, so that at a knot it has
    // exactly the weight it has past it.
    let balance = |m: f64| {
        counted
            .iter()
            .map(|b| {
                let under = if m <= b.lo - RAMP {
                    1.0
                } else {
                    ramp(b.lo - m)
                };
                let over = if m >= b.hi + RAMP {
                    1.0
                } else {
                    ramp(m - b.hi)
                };
                b.bytes * (under - over)
            })
            .sum::<f64>()
            / total
    };
    let mut from = (lowest, balance(lowest));
    if from.1 <= -YIELD {
        return lowest;
    }
    for m in knots
        .iter()
        .copied()
        .filter(|k| (lowest..highest).contains(k))
        .chain([highest])
    {
        let at = balance(m);
        if at <= -YIELD {
            let (p, b) = from;
            return p + (b + YIELD) / (b - at) * (m - p);
        }
        from = (m, at);
    }
    highest
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The level found by 200 halvings of the range.
    fn halved(counted: &[Bounds], lowest: f64, highest: f64) -> f64 {
        let total = bytes(counted);
        let balance = |m: f64| {
            counted
                .iter()
                .map(|b| b.bytes * (ramp(b.lo - m) - ramp(m - b.hi)))
                .sum::<f64>()
                / total
        };
        let (mut a, mut b) = (lowest, highest);
        for _ in 0..200 {
            let m = (a + b) / 2.0;
            if balance(m) > -YIELD {
                a = m;
            } else {
                b = m;
            }
        }
        f64::midpoint(a, b)
    }

    /// splitmix64's next, in [0, 1).
    fn draw(state: &mut u64) -> f64 {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    #[test]
    fn the_level_is_the_balances_root() {
        let mut state = 7;
        for i in 0..20_000 {
            let n = 1 + i % LINKS;
            let mut counted = [Bounds::default(); LINKS];
            for b in counted.iter_mut().take(n) {
                b.lo = 18.0 + 5.0 * draw(&mut state);
                b.hi = b.lo
                    + if draw(&mut state) < 0.3 {
                        0.0
                    } else {
                        3.0 * draw(&mut state)
                    };
                b.bytes = 1.0 + (400_000.0 * draw(&mut state)).floor();
            }
            let counted = counted.get(..n).unwrap_or_default();
            let lowest = 16.0 + 4.0 * draw(&mut state);
            let highest = lowest + FOOT + TOP;
            let (got, want) = (
                level(counted, lowest, highest),
                halved(counted, lowest, highest),
            );
            assert!((got - want).abs() < 1e-9, "{i}: {got} against {want}");
        }
    }

    #[test]
    fn a_flat_balance_at_the_yield_reads_its_lowest_end() {
        // A link of exactly YIELD of the bytes under the others' bounds: the
        // balance is -YIELD from their lo to their hi.
        let one = |lo, hi, bytes| Bounds { lo, hi, bytes };
        let counted = [one(16.1, 16.1, 4.0), one(18.3, 20.0, 96.0)];
        assert_eq!(level(&counted, 12.0, 25.0), 18.3);
    }

    #[test]
    fn a_lone_links_level_stands_a_ramp_of_the_yield_over_its_bound() {
        let b = Bounds {
            lo: 19.5,
            hi: 19.5,
            bytes: 1.0,
        };
        let got = level(&[b], 15.0, 25.0);
        assert!((got - RAMP * YIELD - b.hi).abs() < 1e-12, "{got}");
        // The ends of the range where the bound is past them.
        assert_eq!(level(&[b], 20.0, 25.0), 20.0);
        assert_eq!(level(&[b], 10.0, 15.0), 15.0);
    }

    #[test]
    fn no_link_reads_the_hold_after_the_cut_and_the_cap_before_it() {
        let mut i = Inputs {
            copies: 2.0,
            present: 8.0,
            copy_rate: 125_000.0,
            cut: true,
            taken_2s: 100_000.0,
            taken_10s: 100_000.0,
            ..Inputs::default()
        };
        let t = trace(&i);
        assert_eq!(t.level, None);
        assert_eq!(t.reading, t.hold);
        assert_eq!(t.cap, t.hold + log2(PLAUSIBLE));
        i.cut = false;
        i.taken_2s = 4_000_000.0;
        let t = trace(&i);
        assert_eq!(t.reading, t.cap);
    }
}
