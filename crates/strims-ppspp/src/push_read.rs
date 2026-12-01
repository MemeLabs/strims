// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! PUSH_READ ([`PushRead`]): how a node read the units its parents pushed
//! to it, which it tells them, and what it takes of what its children tell
//! it. It is off until the driver turns it on
//! ([`crate::Runner::set_push_read`]), and while off nothing here is sent,
//! taken or kept. Nothing reads a report but whoever takes it
//! ([`crate::Runner::take_push_reads`]).
//!
//! # Child side
//!
//! `ReadLog` follows the units a peer pushes us. A unit is a signed bin
//! (a munro, or a chunk where the swarm signs each chunk). Its frames are
//! those that carried a verified chunk of it from the stream's open parent
//! that answers no request of ours, each counted whole, header included
//! (`FRAME_HEADER_LEN`), in every unit it carried chunks of. A unit
//! closes when a frame of the peer's carries a later one, or at the
//! runner's tick once no frame of it came for a [`TICK_INTERVAL`]; frames
//! of a closed or an earlier unit count nowhere. A unit that one frame
//! brought has no bytes after its first frame and no span, so no rate:
//! closing drops it.
//!
//! The units closed since the last message, the newest two at most, go to
//! whoever is our open parent in at least `MIN_STREAMS` streams, relays
//! included: a seed whose holders take every stream, and a relay that pushes
//! us two of its own. The gate doesn't make a unit's frames two: where a
//! unit has no more chunks than there are streams, a stream brings at most
//! one chunk of a unit, and a parent's streams may have chunks of different
//! units. The message rides a frame that goes to the peer anyway, else it
//! goes in one of its own at the next tick. At most one goes per channel
//! between ticks.
//!
//! # Clock
//!
//! A unit's first and last reads are the times the runner was given with
//! the frames that carried its first and its last chunk
//! ([`Runner::handle_frame`](crate::Runner::handle_frame)'s `now`): when
//! the driver handed the whole frame over, in the driver's [`Time`], whole
//! milliseconds. The message's design instead has the child's monotonic
//! clock at the platform's resolution (under a millisecond), from the read
//! that brought the first frame's first byte to the one that completed the
//! last frame. Without it:
//!
//! - The clock isn't monotonic: a step of it between a unit's reads is in
//!   the span, and one back makes the span 0.
//! - A frame whose start an earlier read brought counts from its
//!   hand-over.
//! - Frames handed over together have one time, whatever the gaps between
//!   their reads: a browser reads its clock once an event-loop turn. A unit
//!   handed over in one has a span of 0.
//! - Whole-ms ends each put an error in the span, together of 0.41 ms rms.
//!   A unit of 28.9 KB past its first frame that drains at the uplink's
//!   rate, its frames handed over apart, reads its rate with an rms error
//!   of 0.02 octaves at 10 Mbit/s, 0.11 at 40 and 0.27 at 100. At 150,
//!   where the span is 1.5 ms, 46 % of units read 1 ms, a rate that
//!   [`crate::uplink_meter`] takes as not timed (`RATE_MAX`).
//!
//! Such spans serve a meter of links without a bucket up to about 40
//! Mbit/s. A cable's, whose bursts drain at its peak, takes the design's
//! stamps.
//!
//! # Parent side
//!
//! `PushedUnits` keeps the bytes of the latest `UNIT_HISTORY` units we
//! pushed the peer, the channel's headers and a frame's own to the data it
//! carries first. A report is taken unit by unit: one we didn't push on
//! the channel or last pushed `UNIT_MAX_AGE` ago, one at or before the
//! newest we took, or one with a span past `SPAN_MAX` is left out. The
//! bytes taken are at most those we pushed, so a lie about them only
//! lowers the unit's rate, and the span is the peer's to say. A channel
//! takes a message per [`TICK_INTERVAL`], `BURST` at once; the rest are
//! dropped (`BURST`'s docs say which). A message on a channel whose peer
//! takes no stream from us and to whom we pushed nothing is refused.
//!
//! # Swarms
//!
//! A unit's number ([`ReadUnit::unit`]) is its swarm's own, so two swarms
//! of one link have units of the same number. [`PushReadReport`] names the
//! swarm, and the driver maps it and the unit's number to an id of its own
//! on the link (the meter's units are by link and id).

use std::collections::VecDeque;

use strims_base::time::{Duration, Time};
use strims_binmap::Bin;

use crate::codec::{MAX_PUSH_READ_UNITS, PushRead, PushReadUnit};
use crate::meter_obs::{Report, UnitReport};
use crate::runner::{PeerKey, SwarmKey, TICK_INTERVAL};

/// The bytes of a link frame's header, before the body the runner reads
/// and writes.
pub(crate) const FRAME_HEADER_LEN: u64 = 4;
/// A child reports to a peer that is its open parent in at least this many
/// streams.
pub(crate) const MIN_STREAMS: usize = 2;
/// The units a channel remembers pushing: 4 s of pushes at 30 units a
/// second. A report of one that fell out reads as of an unknown unit.
pub(crate) const UNIT_HISTORY: usize = 128;
/// A report of a unit last pushed this long ago isn't taken.
pub(crate) const UNIT_MAX_AGE: Duration = Duration::from_secs(10);
/// The longest read span a unit is taken with.
pub(crate) const SPAN_MAX: Duration = Duration::from_secs(4);
/// The messages a channel takes at once, refilled by one a
/// [`TICK_INTERVAL`]: a link that stalls delivers several together. Of more
/// together the oldest are taken and the newest dropped, since a message is
/// taken or not when it is handled: to take the newest the runner would
/// hold reports back, or take back ones the driver has. A drop loses its
/// units, not those that close after: a child sends at most one message a
/// tick, with the units closed since the one before, and the channel takes
/// the next that comes a tick after the burst.
const BURST: i64 = 8;
/// The reports a peer keeps for the driver; the oldest goes when full.
pub(crate) const REPORTS_PER_PEER: usize = 16;

/// A frame the runner handles: which one, and its bytes on the link.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FrameMark {
    /// Numbers the frames the runner handles.
    seq: u64,
    bytes: u64,
}

impl FrameMark {
    pub(crate) fn new(seq: u64, body: usize) -> FrameMark {
        FrameMark {
            seq,
            bytes: FRAME_HEADER_LEN.saturating_add(body as u64),
        }
    }
}

/// A unit whose frames are still coming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpenUnit {
    bin: Bin,
    first: Time,
    last: Time,
    bytes: u64,
    /// The first frame counted and the last.
    first_frame: u64,
    frame: u64,
}

impl OpenUnit {
    /// Whether one frame brought all of the unit that came.
    fn in_one_frame(&self) -> bool {
        self.first_frame == self.frame
    }
}

/// A channel's reads of the units its peer pushes us (the module docs'
/// child side). Fixed size.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ReadLog {
    open: Option<OpenUnit>,
    /// The newest one or two units to report closed since the last message.
    closed: Option<PushRead>,
    /// The newest unit closed.
    done: Option<Bin>,
    /// A message went since the last tick.
    sent: bool,
    /// The closed units go in a frame of their own if no other goes: the
    /// tick came.
    due: bool,
}

impl ReadLog {
    /// `frame`, read at `now`, carried a chunk of the unit `bin` pushed to
    /// us.
    pub(crate) fn on_push(&mut self, bin: Bin, frame: FrameMark, now: Time) {
        if let Some(u) = self.open.as_mut() {
            if bin == u.bin {
                if u.frame != frame.seq {
                    u.bytes = u.bytes.saturating_add(frame.bytes);
                    u.last = now;
                    u.frame = frame.seq;
                }
                return;
            }
            if bin < u.bin {
                return;
            }
            self.close();
        } else if self.done.is_some_and(|d| bin <= d) {
            return;
        }
        self.open = Some(OpenUnit {
            bin,
            first: now,
            last: now,
            bytes: frame.bytes,
            first_frame: frame.seq,
            frame: frame.seq,
        });
    }

    /// Closes the open unit, to be reported unless one frame brought it.
    fn close(&mut self) {
        let Some(u) = self.open.take() else {
            return;
        };
        self.done = Some(u.bin);
        if u.in_one_frame() {
            return;
        }
        let newest = PushReadUnit {
            bin: u.bin,
            bytes: u.bytes,
            span: (u.last - u.first).as_micros().max(0).unsigned_abs(),
        };
        self.closed = Some(PushRead {
            older: self.closed.map(|c| c.newest),
            newest,
        });
    }

    /// The tick: closes the open unit once no frame of it came for a
    /// [`TICK_INTERVAL`]. Whether closed units wait to be reported, which
    /// the caller makes [due](Self::make_due) or [forgets](Self::forget).
    pub(crate) fn tick(&mut self, now: Time) -> bool {
        if self.open.is_some_and(|u| now - u.last >= TICK_INTERVAL) {
            self.close();
        }
        self.sent = false;
        self.due = false;
        self.closed.is_some()
    }

    /// The closed units go with the next frame, one of their own if none
    /// goes.
    pub(crate) fn make_due(&mut self) {
        self.due = true;
    }

    /// Forgets the closed units: there is no one to report them to.
    pub(crate) fn forget(&mut self) {
        self.closed = None;
        self.due = false;
    }

    /// Whether closed units wait to be reported and no message went since
    /// the tick.
    pub(crate) fn is_waiting(&self) -> bool {
        self.closed.is_some() && !self.sent
    }

    /// Whether the closed units need a frame of their own.
    pub(crate) fn is_due(&self) -> bool {
        self.due && self.is_waiting()
    }

    /// The message that goes now: the closed units, if any wait, on their
    /// own when due, else with another frame (`ride`).
    pub(crate) fn message(&self, ride: bool) -> Option<PushRead> {
        self.closed
            .filter(|_| self.is_waiting() && (self.due || ride))
    }

    /// The message [`message`](Self::message) gave was written.
    pub(crate) fn wrote(&mut self) {
        self.forget();
        self.sent = true;
    }
}

/// A unit we pushed the peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pushed {
    bin: Bin,
    bytes: u64,
    /// When its last frame was written.
    last: Time,
}

/// A unit a child read, as its report is taken ([`PushReadReport`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadUnit {
    /// The unit's signed bin.
    pub bin: Bin,
    /// The bytes of the frames that brought it, at most those we pushed of
    /// it.
    pub bytes: u32,
    /// From the first of them to the last by the child's clock, at most
    /// 4 s.
    pub span: Duration,
}

impl ReadUnit {
    /// The unit's number in its swarm, the same for whoever pushed it: its
    /// bin's index in its layer, saturated.
    pub fn unit(&self) -> u32 {
        u32::try_from(self.bin.layer_offset()).unwrap_or(u32::MAX)
    }
}

/// The units a PUSH_READ is taken with, oldest first.
pub(crate) type ReadUnits = [Option<ReadUnit>; MAX_PUSH_READ_UNITS];

/// A child's PUSH_READ, as far as it was taken: those of its units that
/// name ones we pushed to the peer and whose claims pass the checks
/// ([`Runner::take_push_reads`](crate::Runner::take_push_reads)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PushReadReport {
    pub peer: PeerKey,
    pub swarm: SwarmKey,
    /// When the message came.
    pub at: Time,
    /// One or two, oldest first; the second entry is empty with one.
    pub units: [Option<ReadUnit>; MAX_PUSH_READ_UNITS],
}

impl PushReadReport {
    /// The report as an upload meter takes it ([`crate::meter_obs::Obs`]):
    /// each unit's number, bytes and read span, which are all a PUSH_READ
    /// carries. The swarm stays on this record ([`Self::swarm`]): the driver
    /// maps it and [`ReadUnit::unit`] to the link's id for the unit. A unit's
    /// first read is its clock's 0, and the frames and the report's own bytes
    /// and times are empty.
    pub fn report(&self) -> Report {
        Report {
            units: self
                .units
                .iter()
                .flatten()
                .map(|u| UnitReport {
                    unit: u.unit(),
                    first_us: 0,
                    last_us: u.span.as_micros(),
                    bytes: u.bytes,
                    frames: Vec::new(),
                })
                .collect(),
            ..Report::default()
        }
    }
}

/// What became of a PUSH_READ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PushReadOutcome {
    /// Recorded: the units taken.
    Taken(ReadUnits),
    /// Nothing to record: off, past the rate, or no unit it names can be
    /// taken. Honest peers send these.
    Ignored,
    /// From a peer we push nothing to.
    Refused,
}

/// What we pushed the peer and took of its reports (the module docs'
/// parent side).
#[derive(Clone, Debug, Default)]
pub(crate) struct PushedUnits {
    /// The units pushed, in the order first pushed. Bound:
    /// [`UNIT_HISTORY`].
    units: VecDeque<Pushed>,
    /// The newest unit taken from a report.
    taken: Option<Bin>,
    /// When the burst is whole again (a GCRA's theoretical arrival time);
    /// `None` before the first message.
    refilled: Option<Time>,
}

impl PushedUnits {
    /// `bytes` of the unit `bin` were written to the peer at `now`.
    pub(crate) fn pushed(&mut self, bin: Bin, bytes: u64, now: Time) {
        if let Some(p) = self.units.iter_mut().rev().find(|p| p.bin == bin) {
            p.bytes = p.bytes.saturating_add(bytes);
            p.last = now;
            return;
        }
        if self.units.len() >= UNIT_HISTORY {
            self.units.pop_front();
        }
        self.units.push_back(Pushed {
            bin,
            bytes,
            last: now,
        });
    }

    /// Takes a report at `now`: its units that check out (the module docs),
    /// if any do and the rate admits the message.
    pub(crate) fn take(&mut self, m: &PushRead, now: Time) -> Option<ReadUnits> {
        if !self.admit(now) {
            return None;
        }
        let mut out = [None; MAX_PUSH_READ_UNITS];
        let mut slots = out.iter_mut();
        for u in m.units() {
            let Some(unit) = self.check(&u, now) else {
                continue;
            };
            self.taken = Some(unit.bin);
            if let Some(slot) = slots.next() {
                *slot = Some(unit);
            }
        }
        out.iter().any(Option::is_some).then_some(out)
    }

    /// Whether the rate admits another message at `now`.
    fn admit(&mut self, now: Time) -> bool {
        let slack = TICK_INTERVAL * (BURST - 1);
        let at = self
            .refilled
            // A clock that went back leaves a refill further off than a
            // burst reaches.
            .filter(|&at| at > now && at - now <= slack + TICK_INTERVAL)
            .unwrap_or(now);
        if at - now > slack {
            return false;
        }
        self.refilled = Some(at + TICK_INTERVAL);
        true
    }

    /// The unit `u` claims, if we pushed it lately, took neither it nor a
    /// later one, and its span is sane.
    fn check(&self, u: &PushReadUnit, now: Time) -> Option<ReadUnit> {
        if self.taken.is_some_and(|t| u.bin <= t) {
            return None;
        }
        let p = self.units.iter().rev().find(|p| p.bin == u.bin)?;
        if now - p.last >= UNIT_MAX_AGE {
            return None;
        }
        let span = Duration::from_micros(i64::try_from(u.span).unwrap_or(i64::MAX));
        if span > SPAN_MAX {
            return None;
        }
        Some(ReadUnit {
            bin: u.bin,
            bytes: u32::try_from(u.bytes.min(p.bytes)).unwrap_or(u32::MAX),
            span,
        })
    }
}

/// A channel's PUSH_READ state, while it has any: what we read of the
/// peer's pushes, and what we pushed it and took of its reports.
#[derive(Clone, Debug, Default)]
pub(crate) struct PushReads {
    pub(crate) read: ReadLog,
    pub(crate) pushed: PushedUnits,
}

#[cfg(test)]
#[path = "push_read_test.rs"]
mod tests;
