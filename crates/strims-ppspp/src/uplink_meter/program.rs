// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The meter's program: a pure function of one reading's [`Inputs`], in f64
//! IEEE + − × ÷ and compares with [`strims_base::math`]'s log₂, so every
//! target reads the same bits. It is the algorithm of the docstring of
//! `hack/looped-meter/write_weights2.py` in exact arithmetic, without its
//! net's chords, gates and ramps, over the units a [`UnitRule`] says:
//! `algorithm()` in `hack/looped-meter/tests/test_write_weights2.py` is its
//! reference, and reads [`UnitRule::Latest`]. What [`UnitRule::Window`], the
//! meter's, does otherwise besides is under that rule. Rates are log₂ of bytes
//! per second throughout.
//!
//! 1. **Each link bounds the uplink from below and above**, `lo` and `hi`,
//!    from the units the node pushed on it in the last second that its
//!    neighbour reported ([`UnitRule::Window`]). A unit's rate is its bytes
//!    past its first frame over the neighbour's span from its first read to
//!    its last (one clock, so its offset cancels). The uplink is at least the
//!    rate of the faster of the two newest of them, `lo`: a stall, a window or
//!    other links' frames between a unit's own only lengthen a span. It is at
//!    most `E`, the rate over all of them (their bytes past their first frames
//!    over their summed spans) over the link's share of the bytes pushed in the
//!    same second: while the link's units drained, the uplink drained them and,
//!    where the node's writes interleave, the other links' of the same bursts,
//!    so the units and the share are of one second of the node's takes. `hi`
//!    is the larger of `lo` and `E`. A released unit, whose frames waited at
//!    the neighbour for a lost one, says nothing of the uplink and doesn't
//!    count. Nor does the one before a run of released units, the next older
//!    that would in the order the link took them: delivery in order holds a
//!    unit back behind the ones before it, so that one is the lost frame's,
//!    and its span holds the stall, by which `E` would read low. (Where the
//!    lost frame was the run's own first it is an unharmed one, and the link
//!    has a unit fewer. A stall whose recovery ends inside the next unit, or a
//!    second loss, releases no whole unit and leaves its span counting.) A
//!    link drops out that took no push in the last
//!    second, has no unit that counts, or whose `hi` is under a copy's rate
//!    (its downlink holds it) or under `dl` over `UNDER` (the uplink carried
//!    more than the link says it could).
//!
//!    **`lo` is of the two newest units that count, `E` of all.** A unit's rate
//!    bounds the uplink from below only where its span wasn't compressed, and a
//!    receiver that bunches what it reads (a path's jitter, reads in batches)
//!    compresses some: a unit whose first frame it read late, and its last on
//!    time, reads fast. A maximum over many units, up to `UNITS`, stands over
//!    the uplink by that noise, the more the more units there are; over two it
//!    is biased as much as under [`UnitRule::Latest`], however many the second
//!    holds. `E`'s sums are of all of them, as a ratio of sums has no such bias
//!    in their number. The newest are by the order the link took them in (their
//!    first takes, as [`windows`](super::windows) keeps them), whenever and in
//!    whatever order they were reported. The skips come first: a released unit
//!    is none of the two, nor is the one before a run of them, and a link with
//!    one unit that counts has `lo` of that. A link alone, with all of the
//!    pushed bytes, has `hi` the larger of `lo` and the rate over all of its
//!    units, and reads that.
//! 2. **The level** is the top of where those bounds agree. At a level m the
//!    balance is the share of the bytes on links whose `lo` is over m less
//!    the share on links whose `hi` is under m, each counted in full a
//!    `RAMP` past its bound, so it falls as m rises. The level is where it
//!    comes to −`YIELD`: links that bound it to one side move it, so it is
//!    a byte-weighted median of all the bounds taken at its upper end. `U`,
//!    the uplink the units read, is the level less `RAMP·YIELD`, by which a
//!    lone link's level stands over its bound.
//! 3. **What `U` is believed up to, and down to.** Up to a cap: while the
//!    budget is uncut ([`Ctx::cut`](crate::meter_obs::Ctx); it is again once a
//!    cut is forgotten) `EXPLORE` times what the node carried (the larger of
//!    its last 2 s' and 10 s' bytes a second), so the budget grows until the
//!    units or a queue stop it, and while it is cut `PLAUSIBLE` times the hold.
//!    The **hold** is the budget's memory: the copies it pays for are what the
//!    readings paid for, and (copies + ½)·copy rate/[`alloc`](Inputs::alloc),
//!    the share of a reading the budget spends, reads back as exactly those,
//!    `HOLD_COPIES` at most. Who takes them is no part of it,
//!    neither the links present nor the copies in effect: an audience that
//!    leaves leaves the uplink there. (Under [`UnitRule::Latest`] it is of one
//!    copy a present link at most, as its reference's is.) Past the cap, or
//!    while cut with links of `AGREE` of the bytes or fewer having their `hi`
//!    within it, or where no link counts, the reading is the cap while uncut
//!    and the hold while cut (while uncut too where no link counts behind a
//!    backlog, below). Whichever it is, the hold is its floor, but for a `U`
//!    within the cap with links of over `AGREE` of the bytes under the hold: a
//!    level paid for stays paid for until such links or a queue (4.) say
//!    otherwise, whatever the node carries meanwhile (what that risks is
//!    [`node`](super::node)'s, "A budget it drives").
//!    The bytes are those of the second on every link but the ones 1. drops
//!    for their `hi`: the hold is what all of them pay for, so one whose units
//!    say nothing (none reported, or none that count) is a vote to keep it,
//!    and what few links say moves nothing. Of a `U` past the cap the units
//!    say only that a burst drained that fast, one a shaper's bucket passed or
//!    links' bursts that left whole one after another, so nothing is read
//!    under the hold there: a budget cut on it would carry smaller bursts,
//!    and read fewer again. **Where no link counts while uncut the reading
//!    is the cap while the transports drain**, as it is of a `U` past it: a
//!    node whose units are all reported over a second after their takes, or
//!    whose links take less than a unit a second, grows its budget unread,
//!    `EXPLORE` times what it carried, as long as some of the last ten bins
//!    ended with nothing unsent. **While they are backlogged** (4.'s first
//!    test) **it is the hold**: the cap is for copies that the node hasn't
//!    carried for want of bytes to send, and where bytes stood unsent all of a
//!    second it was short of something else. Of what, no unit says: of the
//!    uplink, or of one link's own window or downlink, the others drained and
//!    room on the uplink. So the budget stays at the copies it pays for, neither
//!    cut nor raised (but by a `dl` that pays for more), until a unit counts, a
//!    bin ends with nothing unsent or a queue is read. A queue that one low
//!    sensor vetoes reads so, as one does that stood as a link joined, whose
//!    base is of the queue. ([`UnitRule::Latest`], as its reference, reads the
//!    cap there.)
//! 4. **A standing queue on the uplink** reads `dl`, the bytes the links took
//!    over 1.9 s less the rise of what their transports hold unsent. It
//!    takes three tests: the transports had unsent bytes at the end of each
//!    of the last ten 100 ms bins; every sensor's latest round trip stood
//!    at least `THETA` above its base; and the units drained at what the
//!    uplink delivers, `U` at most `SATURATED` times `dl`, or no link
//!    counting, or of those that count links of 1 − `AGREE` of the bytes with
//!    their `lo` within `SATURATED` of `dl` either way, or of `UNDER` times a
//!    copy's rate where that is more. A sensor is a link with a base and a
//!    fresh echo: the quiet ones (no push in the last second), whose probes
//!    ride behind no burst of their own, else, without one, any. Without a
//!    sensor the other two tests decide.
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
//! A link's share is the second's and its units are those of the second that
//! are reported by now, so where the shares change in it (a link starts or
//! stops being pushed to) `E` is off by the change until a second after it. A
//! report's values are taken as given, of units the node pushed on the link:
//! the node checks that a unit's bytes are no more than it took of the unit on
//! the link before it observes the report, and a unit that isn't checked is a
//! lie's as any other is (below).
//!
//! # A neighbour that lies
//!
//! A link's reported units reach the program as their bytes and read spans
//! alone, the spans held to `SPAN` and then both to the ranges they are read
//! in. A unit of more bytes than `RATE_MAX` reads in its span doesn't count.
//! They reach the reading only through that link's bounds, in the level's
//! balance and the shares of 3. and 4., weighted by the bytes the node took
//! for it. Whatever units it reports and however many, its `E` is at most its
//! fastest unit's rate over its share of the pushes, so its `hi` lies between
//! its `lo` and that. It can report older units faster than the two newest, its
//! `lo`'s, and so set the two further apart than its share does: at a level
//! between them it weighs for neither side, within the bounds below. A lying
//! link of a share w of the counted links' bytes moves the level at the
//! furthest down to where the others' part of the balance is w − `YIELD`, or
//! up to where it is −w − `YIELD`, and never under the least `hi` that 1.
//! counts.
//!
//! Here w is of the links that count, so an honest link that drops out raises
//! it; in 3.'s shares it is of the pushed bytes of the (at most `LINKS`) present
//! links read, but for those of the ones out for their `hi`, and no link's
//! silence raises it:
//!
//! - A lying link takes none out by its own reports: the others' bounds are of
//!   their own units and of their shares of every push, its own among them
//!   whether it counts or not.
//! - Units it claims released, the one it skips beside them, or units without
//!   the bytes or the time to count are out of its own `lo` and `E` alone, as
//!   units it doesn't report are; with none left its link leaves the count,
//!   and its bytes weigh in 3. for the hold. It reports only units the node
//!   took on its link, dated by the node: one it claims besides is nothing.
//! - A loss on an honest link releases units there, and the link drops out
//!   once no unit of its second counts. Of six equal links, four of which
//!   have a released unit beside two others, a lying one is a sixth; where
//!   those four have no other it is half of the count. Under
//!   [`UnitRule::Latest`] it is half in both.
//! - An honest neighbour that falls silent drops out a second after the node's
//!   last take of a unit it reported, and one whose reports come over a second
//!   after the takes is never in. With every other one out a lying link is all
//!   of the count. With w of the pushed bytes at most `AGREE` the reading is
//!   then the hold while cut, or `dl` where that is more, and anywhere from
//!   there to the cap while uncut (a backlog or not: that link counts); with
//!   more, anywhere from `dl` to the cap.
//!   A lying neighbour drops out so too: to hold a claim it has to go on
//!   reporting it. Under [`UnitRule::Latest`] a last claim counts as long as
//!   its link is pushed to.
//!
//! - **One link's unsent bytes are a backlog.** A neighbour that reads slowly
//!   or not at all leaves some on its link at every bin's end. Where no link
//!   counts while uncut the reading is then the hold, and the budget doesn't
//!   grow: no copy that it pays for goes. One link's units that count, in time,
//!   end that, so it takes a node whose others' aren't (it is told of none, or
//!   they are over a second late).
//! - **3. goes by shares of the pushed bytes.** With w of them at most `AGREE`
//!   it neither brings what 3. reads under the hold where none of the others'
//!   `hi` is, nor raises it off the hold while cut where all of theirs
//!   are past the cap or say nothing; where the others are split on one of
//!   these, it can decide it. With more it can raise the reading to the cap
//!   and bring it down to `dl`. What a reading it raised pays for is the hold
//!   from then on, its claim there or not, and while cut the cap goes up
//!   with it: it can raise the budget reading by reading, past what the
//!   audience takes of it, until the others' links read under the hold or a
//!   queue stands.
//! - **A queue's band goes by shares of the pushed bytes outside it.** With w
//!   at most `AGREE` it neither makes one where the others outside it are more
//!   than `AGREE`, nor breaks one where all of theirs are in it: a band needs
//!   `AGREE` of the pushed bytes or fewer on links that count and have their
//!   `lo` outside it. Links that say nothing weigh in it as agreeing, so that a
//!   lying link beside silent ones breaks none; a standing queue keeps their
//!   units from being read in time.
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
use crate::swarm_controller::legacy::scheduler_peer::push::seed::ALLOC_UTILIZATION;

/// A unit's first frame, which the neighbour has read by its first read: a
/// chunk (4096) with its frame overhead (120) and the unit's signature (96).
const FIRST: f64 = 4312.0;
/// A unit counts once this many bytes follow its first frame.
const UNIT_MIN: f64 = 1024.0;
/// A unit read faster than this many B/s past its first frame was not timed
/// by the uplink: its frames waited for an earlier one (in-order delivery),
/// or its span is under the read clock's resolution. The next power of two
/// over the fastest an access shaper in the sims lets bytes through, a
/// cable bucket's 100 Mbit/s.
const RATE_MAX: f64 = 16_777_216.0;
/// One read this many s sooner than that was released by the end of a
/// stall ...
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
/// While uncut, U is believed up to this many times what the node carried
/// ...
const EXPLORE: f64 = 4.0;
/// ... and while cut up to this many times the hold: twice for a step of the
/// uplink up to twice its rate, and a quarter more for the hold's rounding
/// down to whole copies.
const PLAUSIBLE: f64 = 2.5;
/// The bins a queue's unsent test covers, 100 ms each, the latest first.
pub const QUEUE_BINS: usize = 10;
/// The seconds dl spans (bins 0-18), and the range of it that is read.
const DL_SPAN: f64 = 1.9;
const DL: (f64, f64) = (1024.0, 33_554_432.0);
/// The most copies the hold counts, all of a seed's one budget. A budget that
/// pays for more isn't held at them: it falls to these where it reads the hold.
const HOLD_COPIES: f64 = 64.0;

/// The most units of a link a reading takes, the latest: as many as a copy of
/// an 8.4 Mbit/s stream pushes in a second (a unit is 8 chunks of 4 KiB). Of
/// a faster one's `E` is of the last 32 taken of those reported, a shorter part
/// of the same second, and as large in the mean, a ratio of their sums; `lo` is
/// of the same two. The units are one link's, so a neighbour that reports more
/// takes its own older ones out and no other link's.
pub const UNITS: usize = 32;
/// The newest of a link's units that count which its `lo` is of, as many as
/// [`UnitRule::Latest`] takes.
const NEWEST: usize = 2;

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
    /// Its reported units that the reading's [`UnitRule`] takes, the latest
    /// first (0 bytes of none).
    pub units: [Unit; UNITS],
}

/// Which of a link's reported units its bounds are of, what a released one
/// takes out, whose copies the hold is of, and what a reading without a link
/// that counts is while uncut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnitRule {
    /// Those the node pushed in the last second, which the link's share of the
    /// pushed bytes is of, in the order it took them: of the ones reported,
    /// the latest [`UNITS`]. A released unit doesn't count, nor does the next
    /// older one that would. `lo` is of the two newest that count, `E` of all
    /// of them. A report by a PUSH_READ carries at most
    /// [`MAX_PUSH_READ_UNITS`](crate::codec::MAX_PUSH_READ_UNITS), so of a
    /// neighbour that completes more between two of them these are the latest
    /// of each. The hold is of the copies the budget pays for. Where no link
    /// counts while uncut the reading is the cap, and the hold while the
    /// transports are backlogged.
    #[default]
    Window,
    /// The two latest, whatever their age. A released one takes its link out
    /// with it. The hold is of those copies, one a present link at most. Where
    /// no link counts while uncut the reading is the cap, backlogged or not.
    /// The tokens hold these units ([`Inputs::set`]), and the reference reads
    /// them.
    Latest,
}

/// What a reading reads. Sizes in bytes; bins are 100 ms, the latest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Inputs {
    /// What [`Link::units`] holds.
    pub rule: UnitRule,
    /// The copies the budget pays for, whoever takes them, and a copy's rate,
    /// B/s.
    pub copies: f64,
    pub copy_rate: f64,
    /// The share of a reading the budget spends: a reading R pays for
    /// ⌊alloc·R / copy rate⌋ copies ([`Ctx::alloc`](crate::meter_obs::Ctx);
    /// [`ALLOC_UTILIZATION`] by default).
    pub alloc: f64,
    /// The links present, which [`UnitRule::Latest`] holds the copies to.
    pub present: f64,
    /// The budget is cut ([`Ctx::cut`](crate::meter_obs::Ctx)).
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

impl Default for Inputs {
    fn default() -> Inputs {
        Inputs {
            rule: UnitRule::default(),
            copies: 0.0,
            copy_rate: 0.0,
            alloc: ALLOC_UTILIZATION,
            present: 0.0,
            cut: false,
            push_1s: 0.0,
            taken_2s: 0.0,
            taken_10s: 0.0,
            taken_oldest: 0.0,
            unsent_newest: 0.0,
            unsent_oldest: 0.0,
            unsent_links: [0.0; QUEUE_BINS],
            links: Vec::new(),
        }
    }
}

/// What a reading made of its inputs, in log₂ of bytes per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trace {
    /// The reading.
    pub reading: f64,
    /// What the node delivered over 1.9 s.
    pub dl: f64,
    /// What pays for the copies again.
    pub hold: f64,
    /// What `U` is believed up to.
    pub cap: f64,
    /// `U`, the uplink the units read; none where no link counts.
    pub level: Option<f64>,
    /// What 3. reads, queue or none, at least the hold unless `U` fell under it.
    pub estimate: f64,
    /// 4.: a standing queue.
    pub queue: bool,
    /// The reading is of what a queue's links delivered or of what the units
    /// read, as far as they are believed: not the cap, nor the hold, for want of
    /// their word. The cap is four times what the node carried, which its
    /// transports may have taken and not sent, and past it units say only that a
    /// burst drained.
    pub shown: bool,
}

/// A link's bounds, and its bytes in the last second.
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
    let most = match inputs.rule {
        UnitRule::Window => HOLD_COPIES,
        UnitRule::Latest => inputs.present.min(HOLD_COPIES),
    };
    let hold = log2(inputs.copies.min(most) + 0.5) + copy - log2(inputs.alloc);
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
    // The links that count, and the bytes that 3.'s shares are of.
    let (mut n, mut pushed) = (0, 0.0);
    for l in links.iter().filter(|l| l.push_1s != 0.0) {
        let Some(b) = bounds(l, inputs.rule, inputs.push_1s) else {
            if inputs.rule == UnitRule::Window {
                pushed += l.push_1s;
            }
            continue;
        };
        if b.hi >= floor
            && let Some(slot) = counted.get_mut(n)
        {
            *slot = b;
            n += 1;
            pushed += b.bytes;
        }
    }
    let counted = counted.get(..n).unwrap_or_default();
    let level = (!counted.is_empty()).then(|| level(counted, cap - FOOT, cap + TOP) - RAMP * YIELD);

    let band = floor + log2(UNDER / SATURATED)..=floor + log2(UNDER * SATURATED);
    let drained = level.is_none_or(|u| u <= dl + log2(SATURATED))
        || share(counted, pushed, |b| !band.contains(&b.lo)) <= AGREE + 1e-9;
    let backlog = backlogged(inputs);
    let queue = backlog && !low_sensor(links) && drained;

    let near = !inputs.cut || share(counted, pushed, |b| b.hi < plausible) > AGREE;
    let fell = share(counted, pushed, |b| b.hi < hold) > AGREE;
    let believed = level.filter(|&u| u <= cap && near);
    let estimate = match believed {
        Some(u) if fell => u,
        Some(u) => u.max(hold),
        None if inputs.cut => hold,
        None if level.is_none() && backlog && inputs.rule == UnitRule::Window => hold,
        None => cap.max(hold),
    };
    Trace {
        reading: if queue { dl } else { dl.max(estimate) },
        dl,
        hold,
        cap,
        level,
        estimate,
        queue,
        shown: queue || believed.is_some(),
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

/// The bounds (1.) of a link that took pushes, or `None` where none of its
/// units count.
fn bounds(l: &Link, rule: UnitRule, push: f64) -> Option<Bounds> {
    let (mut lo, mut bytes, mut span) = (f64::NEG_INFINITY, 0.0, 0.0);
    let mut counted = 0;
    // The units so far, the latest first, end in a run of released ones.
    let mut stalled = false;
    for u in &l.units {
        let b = u.bytes - FIRST;
        let s = u.read_span.clamp(SPAN.0, SPAN.1);
        if b / RATE_MAX - s >= RELEASE + RELEASE_RAMP / 2.0 {
            match rule {
                UnitRule::Window => {
                    stalled = true;
                    continue;
                }
                UnitRule::Latest => return None,
            }
        }
        if b >= UNIT_MIN && s >= b / RATE_MAX {
            if std::mem::take(&mut stalled) {
                continue;
            }
            let b = b.clamp(UNIT_BYTES.0, UNIT_BYTES.1);
            let s = s.clamp(UNIT_SPAN.0, UNIT_SPAN.1);
            if counted < NEWEST {
                lo = lo.max(log2(b / s));
            }
            bytes += b;
            span += s;
            counted += 1;
        }
    }
    if counted == 0 {
        return None;
    }
    let e = log2(bytes / span * (1.0 + push) / (1.0 + l.push_1s));
    Some(Bounds {
        lo,
        hi: lo.max(e),
        bytes: l.push_1s,
    })
}

/// The bytes of `counted`.
fn bytes(counted: &[Bounds]) -> f64 {
    counted.iter().map(|b| b.bytes).sum()
}

/// The share of `of` bytes on counted links that `is` true of; 0 of none.
fn share(counted: &[Bounds], of: f64, is: impl Fn(&Bounds) -> bool) -> f64 {
    let on: f64 = counted.iter().filter(|b| is(b)).map(|b| b.bytes).sum();
    if of > 0.0 { on / of } else { 0.0 }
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

    /// A link of a share of 1 MB pushed and of units, the latest first, each of
    /// 32 KiB past its first frame and read in so many ms.
    fn link(share: f64, spans: &[f64]) -> Link {
        let mut units = [Unit::default(); UNITS];
        for (slot, ms) in units.iter_mut().zip(spans) {
            *slot = Unit {
                bytes: 32_768.0 + FIRST,
                read_span: ms / 1e3,
            };
        }
        Link {
            push_1s: 1e6 * share,
            units,
            ..Link::default()
        }
    }

    #[test]
    fn neither_a_released_unit_nor_the_one_it_waited_for_counts() {
        // Read in 0.1 ms a unit is released, and in 1.5 ms untimed.
        let bounds = |spans: &[f64], rule| {
            bounds(&link(0.5, spans), rule, 1e6).map(|b| (b.lo, b.hi, b.bytes))
        };
        let cases: [(&[f64], &[f64]); 9] = [
            (&[0.1, 300.0, 60.0], &[60.0]),
            (&[0.1, 0.1, 0.1, 300.0, 60.0, 50.0], &[60.0, 50.0]),
            (&[0.1, 1.5, 300.0, 60.0], &[60.0]),
            (&[70.0, 0.1, 300.0, 60.0, 0.1, 400.0], &[70.0, 60.0]),
            (&[70.0, 0.1, 300.0, 0.1, 400.0, 60.0], &[70.0, 60.0]),
            (&[300.0, 0.1, 60.0], &[300.0]),
            (&[1.5, 300.0, 60.0], &[300.0, 60.0]),
            (&[0.1, 60.0], &[]),
            (&[0.1], &[]),
        ];
        for (spans, count) in cases {
            let got = bounds(spans, UnitRule::Window);
            assert_eq!(got, bounds(count, UnitRule::Window), "{spans:?}");
            assert_eq!(got.is_none(), count.is_empty(), "{spans:?}");
            let released = spans.contains(&0.1);
            assert_eq!(bounds(spans, UnitRule::Latest).is_none(), released);
        }
    }

    #[test]
    fn the_lower_bound_is_of_the_two_newest_that_count_and_e_of_all() {
        // The spans of the units, the newest first; the fastest of those `lo`
        // is of, and those that count.
        let cases: [(&[f64], f64, &[f64]); 9] = [
            (&[60.0], 60.0, &[60.0]),
            (&[60.0, 50.0], 50.0, &[60.0, 50.0]),
            // Older ones three times as fast are E's alone.
            (&[60.0, 60.0, 20.0, 20.0], 60.0, &[60.0, 60.0, 20.0, 20.0]),
            (&[50.0, 60.0, 20.0, 2.0], 50.0, &[50.0, 60.0, 20.0, 2.0]),
            (&[60.0, 20.0, 50.0], 20.0, &[60.0, 20.0, 50.0]),
            // Skipped are the released ones, the one each run waited for and
            // those that weren't timed.
            (&[0.1, 300.0, 60.0, 50.0, 20.0], 50.0, &[60.0, 50.0, 20.0]),
            (
                &[60.0, 0.1, 300.0, 0.1, 400.0, 50.0, 20.0],
                50.0,
                &[60.0, 50.0, 20.0],
            ),
            (
                &[1.5, 60.0, 0.1, 1.5, 300.0, 50.0, 20.0],
                50.0,
                &[60.0, 50.0, 20.0],
            ),
            (&[60.0, 0.1, 20.0], 60.0, &[60.0]),
        ];
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        for (spans, fastest, count) in cases {
            let lo = log2(32_768.0 / fastest * 1e3);
            let share = (1.0 + 5e5) / (1.0 + 1e6);
            let sum = count.iter().sum::<f64>();
            let e = log2(32_768.0 * count.len() as f64 / sum * 1e3 / share);
            let got = bounds(&link(0.5, spans), UnitRule::Window, 1e6);
            let is = got.is_some_and(|b| near(b.lo, lo) && near(b.hi, lo.max(e)));
            assert!(is, "{spans:?}: {got:?}, {lo} {e}");
        }
    }

    #[test]
    fn a_link_whose_units_say_nothing_weighs_for_the_hold() {
        // While cut, the first link of a share with E at so many times the
        // hold, and the second of the rest with `then`.
        let copy_rate = 125_000.0;
        let hold = 4.5 * copy_rate / ALLOC_UTILIZATION;
        let reading = |share: f64, times: f64, then: &[f64], rule| {
            let span = 32_768.0 / (share * times * hold) * 1e3;
            let i = Inputs {
                rule,
                copies: 4.0,
                present: 8.0,
                copy_rate,
                cut: true,
                push_1s: 1e6,
                links: vec![link(share, &[span]), link(1.0 - share, then)],
                ..Inputs::default()
            };
            let t = trace(&i);
            ((t.reading - t.hold) * 100.0).round() / 100.0
        };
        let times = |x: f64| (log2(x) * 100.0).round() / 100.0;
        // Read in 1 s its `hi` is under a copy's rate; released, it isn't read.
        let (held, released): (&[f64], &[f64]) = (&[1_000.0], &[0.1, 60.0]);
        for x in [1.5, 0.5] {
            for rule in [UnitRule::Window, UnitRule::Latest] {
                // Of more than a third of the bytes it decides ...
                for then in [&[], held, released] {
                    assert_eq!(reading(0.4, x, then, rule), times(x), "{x} {rule:?}");
                }
                // ... and of less, of those but a link's out for its `hi`; by
                // the reference's rule of those of links that count.
                assert_eq!(reading(0.3, x, held, rule), times(x), "{x} {rule:?}");
                let want = match rule {
                    UnitRule::Window => 0.0,
                    UnitRule::Latest => times(x),
                };
                for then in [&[], released] {
                    assert_eq!(reading(0.3, x, then, rule), want, "{x} {rule:?}");
                }
            }
        }
    }

    #[test]
    fn the_hold_is_of_the_copies_paid_for_whoever_is_there() {
        let hold = |rule, copies: f64, present: f64, alloc: f64| {
            let t = trace(&Inputs {
                rule,
                copies,
                present,
                copy_rate: 125_000.0,
                alloc,
                cut: true,
                ..Inputs::default()
            });
            assert_eq!(t.reading, t.hold);
            // What pays for them at the budget's share, and for no more.
            (alloc * 2f64.powf(t.hold) / 125_000.0) as usize
        };
        // At margin 1's share, and at a ceiling study's ends' (0.6 and 1.3
        // of it): a hold of another share would pay for a copy fewer or
        // more.
        for alloc in [ALLOC_UTILIZATION, 0.42, 0.91] {
            for copies in [1.0, 2.0, 3.0, 12.0, 64.0] {
                for present in [0.0, 1.0, 3.0, 200.0] {
                    let window = hold(UnitRule::Window, copies, present, alloc);
                    assert_eq!(window, copies as usize, "{alloc}");
                    let most = copies.min(present) as usize;
                    assert_eq!(hold(UnitRule::Latest, copies, present, alloc), most);
                }
            }
            let most = hold(UnitRule::Window, 500.0, 3.0, alloc);
            assert_eq!(most, HOLD_COPIES as usize, "{alloc}");
        }
        assert_eq!(Inputs::default().alloc, ALLOC_UTILIZATION);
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

    #[test]
    fn a_backlog_without_a_link_that_counts_reads_the_hold_while_uncut() {
        let sensor = |excess: f64| Link {
            base: 0.03,
            rtt: 0.03 + excess,
            echo_age: 0.1,
            ..Link::default()
        };
        // 0.2 MB/s carried, or 2: the hold is 0.45 MB/s and the cap 0.8 or 8.
        let i = |taken: f64, rule| Inputs {
            rule,
            copies: 2.0,
            present: 8.0,
            copy_rate: 125_000.0,
            taken_2s: taken,
            taken_10s: taken,
            unsent_links: [1.0; QUEUE_BINS],
            push_1s: 1e6,
            links: vec![sensor(0.0)],
            ..Inputs::default()
        };
        for taken in [4e5, 4e6] {
            let backlogged = i(taken, UnitRule::Window);
            let t = trace(&backlogged);
            assert_eq!((t.level, t.queue, t.estimate), (None, false, t.hold));
            assert_eq!(t.reading, if taken > 1e6 { t.dl } else { t.hold });
            assert!(t.cap > t.reading + 0.5, "{t:?}");
            // Backlogged in all of the bins, not in some.
            for bin in 0..QUEUE_BINS {
                let mut some = backlogged.clone();
                if let Some(links) = some.unsent_links.get_mut(bin) {
                    *links = 0.0;
                }
                assert_eq!(trace(&some).reading, t.cap, "{bin}");
            }
            // While uncut, and by the meter's rule alone.
            let mut cut = backlogged.clone();
            cut.cut = true;
            assert_eq!(trace(&cut).estimate, t.hold);
            assert_eq!(trace(&i(taken, UnitRule::Latest)).reading, t.cap);
            // A queue, every sensor high, reads `dl`, the hold or not.
            let mut queue = backlogged.clone();
            queue.links = vec![sensor(0.02)];
            let q = trace(&queue);
            assert!(q.queue && q.reading == q.dl, "{q:?}");
        }
        // Where a link counts its units decide: a U under the cap, over the
        // hold, and one past it, the cap.
        for (ms, past) in [(60.0, false), (5.0, true)] {
            let mut counts = i(4e5, UnitRule::Window);
            counts.links.push(link(1.0, &[ms]));
            let t = trace(&counts);
            let u = t.level.unwrap_or_default();
            assert_eq!(u > t.cap, past, "{t:?}");
            assert_eq!(t.reading, if past { t.cap } else { u }, "{t:?}");
            assert!(u > t.hold && !t.queue, "{t:?}");
        }
    }
}
