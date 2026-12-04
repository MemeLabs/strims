// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The body of a meter record ([`Record::Meter`](crate::Record::Meter)):
//! one entry of a runner's meter log ([`strims_ppspp::meter_log`]), every
//! value exact.
//!
//! A meter capture's first meter record is the layout's [`VERSION`], tag
//! `0x3f`, body `tag version:u8`.
//!
//! The record's own time is the entry's [`MeterRecord::at`]; a time-less one
//! ([`Time::NIL`]) says so in its tag. A meter log's times run on the node's
//! clock, and so do a meter capture's records.
//!
//! ```text
//! body = tag:u8 fields
//! tag  = input's kind | 0x40 (`at` is NIL) | 0x80 (a reading follows the fields)
//! ```
//!
//! Integers are the crate's varints. An `f64` is its bits, 8 bytes little
//! endian. A [`Time`] in a body is an `svarint` of the nanoseconds from the
//! record's time, wrapping, so every time, NIL too, comes back as it was. A
//! `PeerKey` or `SwarmKey` is its slot and version (`KeyData::as_ffi`'s halves),
//! so a replay keeps the keys' order. An optional value is a byte, 0 or 1, and
//! then the value. A list is its length and its items.
//!
//! The body of a lost entry (kind [`LOST`]) is the count of records the log
//! left out: a log with one doesn't replay.
//!
//! A body is untrusted input: decoding it allocates no more than its length
//! pays for.

use slotmap::{Key, KeyData};
use strims_base::path::PathReading;
use strims_base::time::{Duration, Stamp, Time};
use strims_binmap::Bin;
use strims_ppspp::meter_log::{
    BudgetFacts, CapacityParts, ChannelFacts, MeterInput, MeterLinkKind, MeterPick, MeterReading,
    MeterRecord, MeterTick, PickedMeter, ReadingParts, SwarmFacts,
};
use strims_ppspp::meter_obs::Class;
use strims_ppspp::{FrameRead, PeerKey, PushReadReport, ReadUnit, SeedAllocation, SwarmKey};

use crate::format::{Dec, put_svarint, put_uvarint};

/// The version of this layout.
pub const VERSION: u8 = 1;

/// The tag of a count of lost records.
pub const LOST: u8 = 0;
/// The tag of the layout's version.
const VERSION_TAG: u8 = 0x3f;
const NIL_AT: u8 = 0x40;
const HAS_READING: u8 = 0x80;
const KIND: u8 = 0x3f;

const HINT: u8 = 1;
const METER: u8 = 2;
const PEER_ADDED: u8 = 3;
const PEER_REMOVED: u8 = 4;
const LINK: u8 = 5;
const SWARM_ADDED: u8 = 6;
const SWARM_REMOVED: u8 = 7;
const TAKEN: u8 = 8;
const CONTROL: u8 = 9;
const WROTE: u8 = 10;
const LINK_WRITTEN: u8 = 11;
const QUEUED: u8 = 12;
const INFO: u8 = 13;
const UNSENT: u8 = 14;
const TICK: u8 = 15;
const RECEIVED: u8 = 16;
const PUSHED: u8 = 17;

const LINK_KINDS: [MeterLinkKind; 4] = [
    MeterLinkKind::Tcp,
    MeterLinkKind::WebSocket,
    MeterLinkKind::DataChannel,
    MeterLinkKind::Other,
];

/// A pick's meter by its byte: the busy time's 0 and the uplink meter 1, as
/// the flag that came first said, then the carried meter.
const PICKED: [PickedMeter; 3] = [PickedMeter::Busy, PickedMeter::Uplink, PickedMeter::Carried];

/// A reading's meter by its byte, as [`PICKED`].
const BUSY_READING: u8 = 0;
const UPLINK_READING: u8 = 1;
const CARRIED_READING: u8 = 2;

const ALLOCATIONS: [SeedAllocation; 3] = [
    SeedAllocation::Default,
    SeedAllocation::Admission,
    SeedAllocation::Adaptive,
];

/// What one meter record holds.
// An entry is decoded and applied one at a time.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum MeterEntry {
    /// A record of the log, in order.
    Record(MeterRecord),
    /// Records the log left out here.
    Lost(u64),
    /// The layout the records after it are in.
    Version(u8),
}

/// Appends the body that gives the layout's version.
pub fn encode_version(buf: &mut Vec<u8>) {
    buf.extend_from_slice(&[VERSION_TAG, VERSION]);
}

/// Appends the body of a count of lost records.
pub fn encode_lost(count: u64, buf: &mut Vec<u8>) {
    buf.push(LOST);
    put_uvarint(buf, count);
}

/// Appends the body of `r`, to be written in a record at `time`: `r.at`, or
/// any time when that is NIL.
pub fn encode(r: &MeterRecord, time: Time, buf: &mut Vec<u8>) {
    let MeterRecord { at, input, read } = r;
    let start = buf.len();
    buf.push(0);
    let mut e = Enc { buf, time };
    let kind = e.input(input);
    if let Some(read) = read {
        e.reading(read);
    }
    let mut tag = kind;
    if at.is_nil() {
        tag |= NIL_AT;
    }
    if read.is_some() {
        tag |= HAS_READING;
    }
    if let Some(first) = e.buf.get_mut(start) {
        *first = tag;
    }
}

/// Decodes the body of a record at `time`. Bytes past what this version knows
/// are refused: a replay needs every value.
pub fn decode(time: Time, body: &[u8]) -> Result<MeterEntry, &'static str> {
    let mut d = Body {
        d: Dec::new(body),
        time,
    };
    let tag = d.d.u8()?;
    let entry = if tag == LOST {
        MeterEntry::Lost(d.d.uvarint()?)
    } else if tag == VERSION_TAG {
        MeterEntry::Version(d.d.u8()?)
    } else {
        let input = d.input(tag & KIND)?;
        let read = if tag & HAS_READING != 0 {
            Some(d.reading()?)
        } else {
            None
        };
        let at = if tag & NIL_AT != 0 { Time::NIL } else { time };
        MeterEntry::Record(MeterRecord { at, input, read })
    };
    if !d.d.rest_slice().is_empty() {
        return Err("bytes past the meter record");
    }
    Ok(entry)
}

struct Enc<'a> {
    buf: &'a mut Vec<u8>,
    time: Time,
}

impl Enc<'_> {
    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn u(&mut self, v: u64) {
        put_uvarint(self.buf, v);
    }

    fn n(&mut self, v: usize) {
        self.u(v as u64);
    }

    fn i(&mut self, v: i64) {
        put_svarint(self.buf, v);
    }

    fn flag(&mut self, v: bool) {
        self.u8(u8::from(v));
    }

    fn f(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_bits().to_le_bytes());
    }

    fn opt<T>(&mut self, v: Option<T>, put: impl FnOnce(&mut Self, T)) {
        self.flag(v.is_some());
        if let Some(v) = v {
            put(self, v);
        }
    }

    fn list<T>(&mut self, v: &[T], mut put: impl FnMut(&mut Self, &T)) {
        self.n(v.len());
        for x in v {
            put(self, x);
        }
    }

    fn time(&mut self, t: Time) {
        self.i(t.unix_nanos().wrapping_sub(self.time.unix_nanos()));
    }

    fn dur(&mut self, d: Duration) {
        self.i(d.as_nanos());
    }

    fn key(&mut self, k: KeyData) {
        let ffi = k.as_ffi();
        self.u(ffi & 0xffff_ffff);
        self.u(ffi >> 32);
    }

    fn peer(&mut self, k: PeerKey) {
        self.key(k.data());
    }

    fn swarm(&mut self, k: SwarmKey) {
        self.key(k.data());
    }

    /// Appends the input's fields and returns its kind.
    fn input(&mut self, input: &MeterInput) -> u8 {
        match input {
            MeterInput::Hint(hint) => {
                self.opt(*hint, Self::u);
                HINT
            }
            MeterInput::Meter(pick) => {
                let meter = PICKED.iter().position(|&m| m == pick.meter).unwrap_or(0);
                self.u8(meter as u8);
                self.list(&pick.peers, |e, &p| e.peer(p));
                METER
            }
            &MeterInput::PeerAdded(p) => {
                self.peer(p);
                PEER_ADDED
            }
            &MeterInput::PeerRemoved { peer, clock } => {
                self.peer(peer);
                self.time(clock);
                PEER_REMOVED
            }
            &MeterInput::Link { peer, kind } => {
                self.peer(peer);
                self.u8(match kind {
                    MeterLinkKind::Tcp => 0,
                    MeterLinkKind::WebSocket => 1,
                    MeterLinkKind::DataChannel => 2,
                    MeterLinkKind::Other => 3,
                });
                LINK
            }
            &MeterInput::SwarmAdded { swarm, hybrid } => {
                self.swarm(swarm);
                self.flag(hybrid);
                SWARM_ADDED
            }
            &MeterInput::SwarmRemoved(s) => {
                self.swarm(s);
                SWARM_REMOVED
            }
            &MeterInput::Taken {
                peer,
                class,
                bytes,
                swarm,
                unit,
            } => {
                self.peer(peer);
                self.u8(match class {
                    Class::Push => 0,
                    Class::Answer => 1,
                    Class::Control => 2,
                    Class::Probe => 3,
                    Class::Pad => 4,
                });
                self.u(bytes);
                self.opt(swarm, Self::swarm);
                self.opt(unit, |e, u| e.u(u.into()));
                TAKEN
            }
            &MeterInput::Control { peer, swarm, bytes } => {
                self.peer(peer);
                self.swarm(swarm);
                self.u(bytes);
                CONTROL
            }
            &MeterInput::Wrote { peer, bytes } => {
                self.peer(peer);
                self.u(bytes);
                WROTE
            }
            &MeterInput::LinkWritten { peer, bytes } => {
                self.peer(peer);
                self.u(bytes);
                LINK_WRITTEN
            }
            &MeterInput::Queued {
                backlog,
                budget,
                pushes,
            } => {
                self.u8(u8::from(backlog) | u8::from(budget) << 1 | u8::from(pushes) << 2);
                QUEUED
            }
            MeterInput::Info => INFO,
            &MeterInput::Unsent { peer, bytes } => {
                self.peer(peer);
                self.opt(bytes, Self::u);
                UNSENT
            }
            MeterInput::Tick(t) => {
                self.tick(t);
                TICK
            }
            &MeterInput::Received { peer, read } => {
                self.peer(peer);
                let FrameRead { started, read, len } = read;
                self.opt(started, |e, s| e.i(s.as_nanos()));
                // The frame's last read, from its first when there is one.
                let from = started.map_or(0, Stamp::as_nanos);
                self.opt(read, |e, s| e.i(s.as_nanos().wrapping_sub(from)));
                self.n(len);
                RECEIVED
            }
            &MeterInput::Pushed {
                peer,
                swarm,
                unit,
                stream,
                bytes,
                requested,
                parent,
            } => {
                self.peer(peer);
                self.swarm(swarm);
                self.u(unit.into());
                self.u(stream.into());
                self.u(bytes.into());
                self.u8(u8::from(requested) | u8::from(parent) << 1);
                PUSHED
            }
        }
    }

    fn tick(&mut self, t: &MeterTick) {
        let MeterTick {
            links,
            reports,
            hint,
            reads_unsent,
            swarms,
            channels,
        } = t;
        self.list(links, |e, &(peer, path)| {
            e.peer(peer);
            e.opt(path, Self::path);
        });
        self.list(reports, |e, &r| e.report(r));
        self.opt(*hint, Self::u);
        self.flag(*reads_unsent);
        self.list(swarms, Self::swarm_facts);
        self.list(channels, |e, c| {
            let &ChannelFacts {
                peer,
                swarm,
                takes,
                gives,
                queued_push_bytes,
                queued_answer_bytes,
            } = c;
            e.peer(peer);
            e.swarm(swarm);
            e.n(takes);
            e.n(gives);
            e.u(queued_push_bytes);
            e.u(queued_answer_bytes);
        });
    }

    fn path(&mut self, p: PathReading) {
        let PathReading {
            samples,
            at,
            rtt,
            base,
            recent_min,
            in_flight,
            rate,
            queued,
            written_since,
        } = p;
        self.u(samples);
        self.time(at);
        self.dur(rtt);
        self.opt(base, Self::dur);
        self.opt(recent_min, Self::dur);
        self.u(in_flight);
        self.opt(rate, Self::u);
        self.opt(queued, Self::u);
        self.u(written_since);
    }

    fn report(&mut self, r: PushReadReport) {
        let PushReadReport {
            peer,
            swarm,
            at,
            units,
        } = r;
        self.peer(peer);
        self.swarm(swarm);
        self.time(at);
        for unit in units {
            self.opt(unit, |e, ReadUnit { bin, bytes, span }| {
                e.u(bin.0);
                e.u(bytes.into());
                e.dur(span);
            });
        }
    }

    fn swarm_facts(&mut self, s: &SwarmFacts) {
        let SwarmFacts {
            swarm,
            seed,
            allocation,
            pinned,
            streams,
            stream_rate,
            early_rate,
            elapsed,
            neighbours,
            budget,
            ref children,
            interior,
            ref parents,
            committed,
        } = *s;
        self.swarm(swarm);
        self.flag(seed);
        self.u8(match allocation {
            SeedAllocation::Default => 0,
            SeedAllocation::Admission => 1,
            SeedAllocation::Adaptive => 2,
        });
        self.flag(pinned);
        self.u(streams.into());
        self.f(stream_rate);
        self.opt(early_rate, Self::f);
        self.dur(elapsed);
        self.n(neighbours);
        self.opt(budget, |e, b| {
            let BudgetFacts {
                measured,
                slots,
                paid,
                copies,
                window,
                cut,
                window_cut,
                rate,
                binds,
            } = b;
            e.flag(measured);
            e.n(slots);
            e.n(paid);
            e.n(copies);
            e.n(window);
            e.flag(cut);
            e.flag(window_cut);
            e.f(rate);
            e.flag(binds);
        });
        self.list(children, |e, &c| e.n(c));
        self.opt(interior, |e, s| e.u(s.into()));
        self.list(parents, |e, &p| e.opt(p, Self::peer));
        self.f(committed);
    }

    fn reading(&mut self, r: &MeterReading) {
        let ReadingParts {
            rate,
            busy,
            budget_busy,
            busy_recent,
            push_busy_recent,
            hint,
            others,
            queue_delay,
            latest_delay,
            delivered,
            capacity,
        } = r.parts();
        self.u(rate);
        self.f(busy);
        self.opt(budget_busy, Self::f);
        self.f(busy_recent);
        self.f(push_busy_recent);
        self.opt(hint, Self::u);
        self.f(others);
        self.opt(queue_delay, Self::dur);
        self.opt(latest_delay, Self::dur);
        self.f(delivered);
        match capacity {
            CapacityParts::Busy {
                latest_floor,
                drained,
                draining,
                written_peak,
            } => {
                self.u8(BUSY_READING);
                self.opt(latest_floor, Self::dur);
                self.opt(drained, Self::f);
                self.flag(draining);
                self.f(written_peak);
            }
            CapacityParts::Uplink {
                capacity,
                queue,
                shown,
            } => {
                self.u8(UPLINK_READING);
                self.opt(capacity, Self::f);
                self.flag(queue);
                self.flag(shown);
            }
            CapacityParts::Carried { capacity, queue } => {
                self.u8(CARRIED_READING);
                self.opt(capacity, Self::f);
                self.flag(queue);
            }
        }
    }
}

struct Body<'a> {
    d: Dec<'a>,
    time: Time,
}

impl Body<'_> {
    fn u(&mut self) -> Result<u64, &'static str> {
        self.d.uvarint()
    }

    fn n(&mut self) -> Result<usize, &'static str> {
        usize::try_from(self.u()?).map_err(|_| "count past usize")
    }

    fn u32(&mut self) -> Result<u32, &'static str> {
        u32::try_from(self.u()?).map_err(|_| "value past u32")
    }

    fn u16(&mut self) -> Result<u16, &'static str> {
        u16::try_from(self.u()?).map_err(|_| "value past u16")
    }

    fn i(&mut self) -> Result<i64, &'static str> {
        self.d.svarint()
    }

    fn bits(&mut self, max: u8) -> Result<u8, &'static str> {
        let b = self.d.u8()?;
        if b > max {
            return Err("unknown flags or kind");
        }
        Ok(b)
    }

    fn flag(&mut self) -> Result<bool, &'static str> {
        Ok(self.bits(1)? == 1)
    }

    fn f(&mut self) -> Result<f64, &'static str> {
        let mut a = [0u8; 8];
        for b in &mut a {
            *b = self.d.u8()?;
        }
        Ok(f64::from_bits(u64::from_le_bytes(a)))
    }

    fn opt<T>(
        &mut self,
        get: impl FnOnce(&mut Self) -> Result<T, &'static str>,
    ) -> Result<Option<T>, &'static str> {
        Ok(if self.flag()? { Some(get(self)?) } else { None })
    }

    /// A list; every item takes a byte at least, which bounds what a count
    /// can make it allocate.
    fn list<T>(
        &mut self,
        mut get: impl FnMut(&mut Self) -> Result<T, &'static str>,
    ) -> Result<Vec<T>, &'static str> {
        let n = self.n()?;
        if n > self.d.rest_slice().len() {
            return Err("list longer than the record");
        }
        let mut v = Vec::new();
        for _ in 0..n {
            v.push(get(self)?);
        }
        Ok(v)
    }

    fn time(&mut self) -> Result<Time, &'static str> {
        let d = self.i()?;
        Ok(Time::from_unix_nanos(
            self.time.unix_nanos().wrapping_add(d),
        ))
    }

    fn dur(&mut self) -> Result<Duration, &'static str> {
        Ok(Duration::from_nanos(self.i()?))
    }

    fn key(&mut self) -> Result<KeyData, &'static str> {
        let slot = self.u32()?;
        let version = self.u32()?;
        // A key's version is odd; `from_ffi` would make it so.
        if version % 2 == 0 {
            return Err("not a key");
        }
        Ok(KeyData::from_ffi(
            u64::from(version) << 32 | u64::from(slot),
        ))
    }

    fn peer(&mut self) -> Result<PeerKey, &'static str> {
        Ok(self.key()?.into())
    }

    fn swarm(&mut self) -> Result<SwarmKey, &'static str> {
        Ok(self.key()?.into())
    }

    fn input(&mut self, kind: u8) -> Result<MeterInput, &'static str> {
        Ok(match kind {
            HINT => MeterInput::Hint(self.opt(Self::u)?),
            METER => MeterInput::Meter(MeterPick {
                meter: *PICKED
                    .get(usize::from(self.bits(PICKED.len() as u8 - 1)?))
                    .ok_or("unknown meter")?,
                peers: self.list(Self::peer)?,
            }),
            PEER_ADDED => MeterInput::PeerAdded(self.peer()?),
            PEER_REMOVED => MeterInput::PeerRemoved {
                peer: self.peer()?,
                clock: self.time()?,
            },
            LINK => MeterInput::Link {
                peer: self.peer()?,
                kind: *LINK_KINDS
                    .get(usize::from(self.d.u8()?))
                    .ok_or("unknown link kind")?,
            },
            SWARM_ADDED => MeterInput::SwarmAdded {
                swarm: self.swarm()?,
                hybrid: self.flag()?,
            },
            SWARM_REMOVED => MeterInput::SwarmRemoved(self.swarm()?),
            TAKEN => MeterInput::Taken {
                peer: self.peer()?,
                class: *Class::ALL
                    .get(usize::from(self.d.u8()?))
                    .ok_or("unknown class")?,
                bytes: self.u()?,
                swarm: self.opt(Self::swarm)?,
                unit: self.opt(Self::u32)?,
            },
            CONTROL => MeterInput::Control {
                peer: self.peer()?,
                swarm: self.swarm()?,
                bytes: self.u()?,
            },
            WROTE => MeterInput::Wrote {
                peer: self.peer()?,
                bytes: self.u()?,
            },
            LINK_WRITTEN => MeterInput::LinkWritten {
                peer: self.peer()?,
                bytes: self.u()?,
            },
            QUEUED => {
                let b = self.bits(7)?;
                MeterInput::Queued {
                    backlog: b & 1 != 0,
                    budget: b & 2 != 0,
                    pushes: b & 4 != 0,
                }
            }
            INFO => MeterInput::Info,
            UNSENT => MeterInput::Unsent {
                peer: self.peer()?,
                bytes: self.opt(Self::u)?,
            },
            TICK => MeterInput::Tick(Box::new(self.tick()?)),
            RECEIVED => {
                let peer = self.peer()?;
                let started = self.opt(Self::i)?;
                let from = started.unwrap_or(0);
                let read = self.opt(Self::i)?;
                MeterInput::Received {
                    peer,
                    read: FrameRead {
                        started: started.map(Stamp::from_nanos),
                        read: read.map(|d| Stamp::from_nanos(from.wrapping_add(d))),
                        len: self.n()?,
                    },
                }
            }
            PUSHED => {
                let peer = self.peer()?;
                let swarm = self.swarm()?;
                let unit = self.u32()?;
                let stream = self.u16()?;
                let bytes = self.u32()?;
                let b = self.bits(3)?;
                MeterInput::Pushed {
                    peer,
                    swarm,
                    unit,
                    stream,
                    bytes,
                    requested: b & 1 != 0,
                    parent: b & 2 != 0,
                }
            }
            _ => return Err("unknown meter input"),
        })
    }

    fn tick(&mut self) -> Result<MeterTick, &'static str> {
        Ok(MeterTick {
            links: self.list(|d| Ok((d.peer()?, d.opt(Self::path)?)))?,
            reports: self.list(Self::report)?,
            hint: self.opt(Self::u)?,
            reads_unsent: self.flag()?,
            swarms: self.list(Self::swarm_facts)?,
            channels: self.list(|d| {
                Ok(ChannelFacts {
                    peer: d.peer()?,
                    swarm: d.swarm()?,
                    takes: d.n()?,
                    gives: d.n()?,
                    queued_push_bytes: d.u()?,
                    queued_answer_bytes: d.u()?,
                })
            })?,
        })
    }

    fn path(&mut self) -> Result<PathReading, &'static str> {
        Ok(PathReading {
            samples: self.u()?,
            at: self.time()?,
            rtt: self.dur()?,
            base: self.opt(Self::dur)?,
            recent_min: self.opt(Self::dur)?,
            in_flight: self.u()?,
            rate: self.opt(Self::u)?,
            queued: self.opt(Self::u)?,
            written_since: self.u()?,
        })
    }

    fn report(&mut self) -> Result<PushReadReport, &'static str> {
        let peer = self.peer()?;
        let swarm = self.swarm()?;
        let at = self.time()?;
        let unit = |d: &mut Self| {
            Ok(ReadUnit {
                bin: Bin(d.u()?),
                bytes: d.u32()?,
                span: d.dur()?,
            })
        };
        Ok(PushReadReport {
            peer,
            swarm,
            at,
            units: [self.opt(unit)?, self.opt(unit)?],
        })
    }

    fn swarm_facts(&mut self) -> Result<SwarmFacts, &'static str> {
        Ok(SwarmFacts {
            swarm: self.swarm()?,
            seed: self.flag()?,
            allocation: *ALLOCATIONS
                .get(usize::from(self.d.u8()?))
                .ok_or("unknown allocation")?,
            pinned: self.flag()?,
            streams: self.u16()?,
            stream_rate: self.f()?,
            early_rate: self.opt(Self::f)?,
            elapsed: self.dur()?,
            neighbours: self.n()?,
            budget: self.opt(|d| {
                Ok(BudgetFacts {
                    measured: d.flag()?,
                    slots: d.n()?,
                    paid: d.n()?,
                    copies: d.n()?,
                    window: d.n()?,
                    cut: d.flag()?,
                    window_cut: d.flag()?,
                    rate: d.f()?,
                    binds: d.flag()?,
                })
            })?,
            children: self.list(Self::n)?,
            interior: self.opt(Self::u16)?,
            parents: self.list(|d| d.opt(Self::peer))?,
            committed: self.f()?,
        })
    }

    fn reading(&mut self) -> Result<MeterReading, &'static str> {
        Ok(MeterReading::from_parts(ReadingParts {
            rate: self.u()?,
            busy: self.f()?,
            budget_busy: self.opt(Self::f)?,
            busy_recent: self.f()?,
            push_busy_recent: self.f()?,
            hint: self.opt(Self::u)?,
            others: self.f()?,
            queue_delay: self.opt(Self::dur)?,
            latest_delay: self.opt(Self::dur)?,
            delivered: self.f()?,
            capacity: match self.bits(CARRIED_READING)? {
                BUSY_READING => CapacityParts::Busy {
                    latest_floor: self.opt(Self::dur)?,
                    drained: self.opt(Self::f)?,
                    draining: self.flag()?,
                    written_peak: self.f()?,
                },
                UPLINK_READING => CapacityParts::Uplink {
                    capacity: self.opt(Self::f)?,
                    queue: self.flag()?,
                    shown: self.flag()?,
                },
                _ => CapacityParts::Carried {
                    capacity: self.opt(Self::f)?,
                    queue: self.flag()?,
                },
            },
        }))
    }
}
