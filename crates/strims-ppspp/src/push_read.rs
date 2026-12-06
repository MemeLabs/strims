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
//! ([`FrameRead::len`]), in every unit it carried chunks of. A unit
//! closes when a frame of the peer's carries a later one, or at the
//! runner's tick once no frame of it came for a [`TICK_INTERVAL`]; frames
//! of a closed or an earlier unit count nowhere. A unit that one frame
//! brought has no bytes after its first frame, so no rate: closing drops
//! it.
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
//! A unit spans from the read that brought the first byte of its first frame
//! ([`FrameRead::started`]) to the one that completed its last
//! ([`FrameRead::read`]), by the driver's [`Stamp`]s: its monotonic clock,
//! read as its transport delivered each read's bytes. The time a frame is
//! handed over at ([`Runner::handle_frame`](crate::Runner::handle_frame)'s
//! `now`) only closes units. It is whole milliseconds, one for the frames of
//! a pass, and it comes with a whole frame, where a byte stream brings a
//! unit's first in pieces: a sender's write blocks interleave across its
//! links and cut the frame, whose tail comes after the other links' blocks. A
//! unit timed from its first frame's hand-over leaves that out, and reads
//! faster than it drained.
//!
//! - **When a stamp is taken.** No wait after it is in a span. A browser
//!   stamps a message as its callback runs, and a native node a WebSocket
//!   message as it reads it, before the message's bytes wait for a buffer. A
//!   native TCP link or UDP socket is read only into a free buffer, of the
//!   link's two or the socket's 32, and a WebSocket's next message only once
//!   this one's bytes have theirs: what comes while a busy node holds them
//!   all waits in the kernel and is stamped when one is back. A busy browser
//!   worker's callbacks wait too, and then run together. A first frame
//!   stamped late and a last one on time shorten the span, and the unit's
//!   rate reads over the link's.
//! - **What shares a stamp.** A read has one for all it brought: what the
//!   kernel held, in a native node, and in a browser the last message's where
//!   the read joins several (its `Inbox`), so that the earlier ones' come
//!   late. Frames of one read have no time between them, and a unit all of
//!   one read spans 0. The meter ([`crate::uplink_meter::program`]) takes such
//!   a unit as released, and leaves out the one before a run of them too.
//! - **WebSocket messages** are stamped whole. A message is a write of the
//!   sender's, at most 16 KiB of a native node's (`DEFAULT_NOTSENT_LOWAT`,
//!   about four frames) and 64 KiB of a browser's, and what it brought of a
//!   unit drained before the stamp the unit starts at. The meter takes off
//!   one frame's bytes for that (4312), so a unit of 33 KB whose first message
//!   held 16 KiB of it reads about 1.7 times its rate: the bias of a
//!   hand-over's time, which the stamps leave on a WebSocket. A WebRTC message
//!   holds one chunk's frame (`WebRtcConfig::max_message`, 4.5 KB).
//! - **Resolution.** A native node's stamps are nanoseconds. strims-sim's are
//!   the steps of its run (`Scenario::tick`, 250 µs), and every span in one is
//!   a multiple of them. A browser's are `performance.now()`'s: 100 µs in
//!   Chromium and 1 ms in Firefox, 5 and 20 µs in a cross-origin isolated
//!   page, each reading rounded down to its step or up to the next at random.
//!   Safari's, on iOS too, are unknown here. A span is told in whole
//!   microseconds. Ends floored to steps of r put 0.41 r rms in it, and ends
//!   rounded at random 0.58 r. A unit of 28.9 KB past its first frame that
//!   drains at the uplink's rate, as the meter times them, then reads its rate
//!   with an rms error, in octaves, of 0.07 at 100 Mbit/s in a sim; of 0.014
//!   at 40 Mbit/s, 0.036 at 100 and 0.054 at 150 in Chromium; and of 0.15 at
//!   40 and 0.40 at 100 in Firefox, where 5 % of units read 1 ms at 100, which
//!   the meter takes as released. It counts none that reads over 134 Mbit/s
//!   (`RATE_MAX`).
//! - A clock that goes back between a unit's reads makes the span 0, never
//!   negative. A driver's doesn't, unless its platform has no monotonic one
//!   (a browser scope without `performance` reads `Date.now()`).
//! - A unit whose first frame or last came without its stamp isn't timed:
//!   closing drops it as it does a unit of one frame, since the runner has no
//!   other time of a read. Every node's frames have both stamps;
//!   [`FrameRead::default`] has none.
//!
//! # Parent side
//!
//! `PushedUnits` keeps the bytes of the latest `UNIT_HISTORY` units we
//! pushed the peer, the channel's headers and a frame's own to the data it
//! carries first. A report is taken unit by unit: one we didn't push on
//! the channel or last pushed `UNIT_MAX_AGE` ago, one at or before the
//! newest we took, or one with a span past `SPAN_MAX` is left out. The
//! bytes taken are at most those we pushed, so a lie about them only
//! lowers the unit's rate, and the span is the peer's to say, 0 too. A
//! channel takes a message per [`TICK_INTERVAL`], `BURST` at once; the rest
//! are dropped (`BURST`'s docs say which). A message on a channel whose peer
//! takes no stream from us and to whom we pushed nothing is refused.
//!
//! # Swarms
//!
//! A unit's number ([`ReadUnit::unit`]) is its swarm's own, so two swarms
//! of one link have units of the same number. [`PushReadReport`] names the
//! swarm, and the driver maps it and the unit's number to an id of its own
//! on the link (the meter's units are by link and id).

use std::collections::VecDeque;

use strims_base::time::{Duration, Stamp, Time};
use strims_binmap::Bin;

use crate::codec::{MAX_PUSH_READ_UNITS, PushRead, PushReadUnit};
use crate::meter_obs::{Report, UnitReport};
use crate::runner::{FrameRead, PeerKey, SwarmKey, TICK_INTERVAL};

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
/// The longest read span a unit is taken with, its first frame's wait for
/// its tail included.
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

/// A frame the runner handles: which one, and how it was read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameMark {
    /// Numbers the frames the runner handles.
    seq: u64,
    read: FrameRead,
}

impl FrameMark {
    pub(crate) fn new(seq: u64, read: FrameRead) -> FrameMark {
        FrameMark { seq, read }
    }

    /// The frame's number: the runner numbers the frames it handles while
    /// PUSH_READs are on, from 1.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// How the transport read the frame.
    pub fn read(&self) -> FrameRead {
        self.read
    }

    fn bytes(&self) -> u64 {
        self.read.len as u64
    }
}

/// A unit whose frames are still coming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpenUnit {
    bin: Bin,
    /// When the first frame counted started and the last was read.
    started: Option<Stamp>,
    read: Option<Stamp>,
    /// When the last was handed over.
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

    /// From the first frame's first byte to the last frame's last, in whole
    /// µs, if both were stamped.
    fn span(&self) -> Option<u64> {
        let span = self.read? - self.started?;
        Some(span.as_micros().max(0).unsigned_abs())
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
    /// `frame`, handed over at `now`, carried a chunk of the unit `bin`
    /// pushed to us.
    pub(crate) fn on_push(&mut self, bin: Bin, frame: FrameMark, now: Time) {
        if let Some(u) = self.open.as_mut() {
            if bin == u.bin {
                if u.frame != frame.seq {
                    u.bytes = u.bytes.saturating_add(frame.bytes());
                    u.read = frame.read.read;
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
            started: frame.read.started,
            read: frame.read.read,
            last: now,
            bytes: frame.bytes(),
            first_frame: frame.seq,
            frame: frame.seq,
        });
    }

    /// Closes the open unit, to be reported unless one frame brought it or
    /// it wasn't timed.
    fn close(&mut self) {
        let Some(u) = self.open.take() else {
            return;
        };
        self.done = Some(u.bin);
        if u.in_one_frame() {
            return;
        }
        let Some(span) = u.span() else {
            return;
        };
        let newest = PushReadUnit {
            bin: u.bin,
            bytes: u.bytes,
            span,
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
    /// From the read that brought the first's first byte to the one that
    /// completed the last, by the child's clock, as it says: at most 4 s.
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
