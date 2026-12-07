// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A node's meter inputs: all that its capacity meter is handed, and what a
//! meter of any role could read of the node, as values ([`MeterInput`]) that
//! can be logged and replayed.
//!
//! # The values
//!
//! The inputs themselves are [`crate::candidate_meter`]'s, which a candidate's
//! designer reads, and are re-exported here. The runner's own meters take none
//! of [`MeterInput::Link`], [`MeterInput::Control`],
//! [`MeterInput::LinkWritten`], [`MeterInput::Received`] and
//! [`MeterInput::Pushed`] but the carried meter
//! ([`UploadMeterKind::Carried`](crate::UploadMeterKind::Carried)), which takes
//! every input as a candidate is handed it ([`Delivered`]).
//! [`MeterInput::Meter`] says the node picked the uplink meter, of the links
//! `peers` in this order, or the busy time's or the carried meter, of which
//! `peers` is empty; the new one starts blank. With the log off, a tick's
//! [`MeterTick::reports`] and [`MeterTick::swarms`] are filled only while the
//! uplink meter or the carried meter runs, and the rest of it as the log has it
//! only while the carried meter does: that one is handed what the log would
//! keep, log or not.
//!
//! [`Delivered`]: crate::candidate_meter::input::Delivered
//!
//! # One path
//!
//! Every call that moves the runner's meter is a [`MeterInput`], which the
//! meter applies; with the log on
//! ([`Runner::set_meter_log`](crate::Runner::set_meter_log)) it is kept too,
//! in the order applied. [`MeterReplay`] applies the records to a meter of its
//! own, so a replay runs the code the node ran, and reads what it read, bit
//! for bit. Each [`MeterInput::Info`] record carries what the live meter
//! answered ([`MeterRecord::read`]) to check that by; it is the meter's output
//! and no input. With the log off a tick hands the meter the same values
//! without making a record of them
//! ([`MeterInput::Tick`]).
//!
//! Beside what the meter takes, the log has what a meter could take: facts of
//! every hybrid swarm and channel at each tick ([`MeterTick`]), PUSH_READs
//! whichever meter runs, what the node received
//! ([`MeterInput::Received`], [`MeterInput::Pushed`]), the swarms its control
//! bytes were of ([`MeterInput::Control`]), each link's kind
//! ([`MeterInput::Link`]) and what the transports under the links took
//! ([`MeterInput::LinkWritten`]). It holds no peer's id or name: a peer is its
//! [`PeerKey`](crate::PeerKey) and a swarm its [`SwarmKey`](crate::SwarmKey),
//! whose order a replay keeps.
//!
//! # Completeness
//!
//! A log is its records in the order made. Records over the cap between drains
//! are counted ([`Runner::drain_meter_log`](crate::Runner::drain_meter_log)),
//! and a log that lost any doesn't replay. A runner that is dropped, as a node
//! that crashes is, takes the records not yet drained with it and counts none:
//! such a log is a prefix of the node's, which replays as far as it goes, and a
//! consumer takes its tail as unknown.
//!
//! # No effect
//!
//! The log changes nothing the node does. With it on the runner takes its
//! children's PUSH_READs at each tick whichever meter runs, so
//! [`Runner::take_push_reads`](crate::Runner::take_push_reads) finds none, and
//! asks for its transports' unsent levels
//! ([`Runner::wants_unsent`](crate::Runner::wants_unsent)); levels that only
//! the log asked for don't pick the meter.

use strims_base::time::{Duration, Time};

use crate::SeedAllocation;
pub use crate::candidate_meter::input::{
    ChannelFacts, MeterInput, MeterLinkKind, MeterTick, SwarmFacts,
};
use crate::runner::PeerKey;
use crate::uplink_meter::node::SeedLoad;
use crate::upload_meter::{
    BusyReading, CapacityReading, CarriedReading, UplinkReading, UploadInfo, UploadMeter,
};

/// Records the log holds between drains; later ones are counted as lost, and
/// a log that lost any doesn't replay.
pub const METER_LOG_CAP: usize = 1 << 16;

impl MeterTick {
    /// What the uplink meter's program is told of the seed's budget: of the
    /// first swarm the node seeds and allocates by its own measurements, if
    /// any.
    pub(crate) fn seed_load(&self) -> Option<SeedLoad> {
        self.swarms.iter().find_map(SwarmFacts::seed_load)
    }
}

impl SwarmFacts {
    /// The uplink meter's word of this swarm's budget; `None` unless the node
    /// seeds it and allocates by its own measurements.
    pub(crate) fn seed_load(&self) -> Option<SeedLoad> {
        if !self.seed || self.allocation == SeedAllocation::Admission || self.pinned {
            return None;
        }
        Some(SeedLoad {
            copies: self.budget.map_or(1, |b| b.paid),
            copy_rate: self.stream_rate * f64::from(self.streams.max(1)),
            lowered: self.budget.is_some_and(|b| b.cut),
            elapsed: self.elapsed,
        })
    }
}

/// What a [`MeterInput::Meter`] says: the meter the node picked, and of the
/// uplink meter the peers it had.
#[derive(Clone, Debug, PartialEq)]
pub struct MeterPick {
    pub meter: PickedMeter,
    pub peers: Vec<PeerKey>,
}

/// A capacity meter a node can have ([`crate::upload_meter`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickedMeter {
    /// The busy time's.
    Busy,
    /// The uplink meter ([`crate::uplink_meter`]).
    Uplink,
    /// The carried meter
    /// ([`UploadMeterKind::Carried`](crate::UploadMeterKind::Carried)).
    Carried,
}

/// An adaptive seed's budget at a tick, as its allocator holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BudgetFacts {
    /// A check has measured it.
    pub measured: bool,
    /// The measured budget, in stream slots.
    pub slots: usize,
    /// The copies it pays for, one at least; before it is measured those in
    /// effect.
    pub paid: usize,
    /// The copies in effect ...
    pub copies: usize,
    /// ... and the window's.
    pub window: usize,
    /// A check lowered the budget for its reading, and it has bound since.
    pub cut: bool,
    /// The window was cut once.
    pub window_cut: bool,
    /// The stream rate (bytes per second) the budget was last set at.
    pub rate: f64,
    /// It pays for fewer copies than there are neighbours.
    pub binds: bool,
}

/// One record of the log.
#[derive(Clone, Debug, PartialEq)]
pub struct MeterRecord {
    /// The node's time of the call. Some calls get none: a peer's removal, a
    /// swarm's coming and going, the hint, a pick and the log's start. Theirs
    /// is the latest of any record before them, so that `at` never steps back
    /// while the node's clock doesn't; [`Time::NIL`] before the runner's first
    /// time.
    pub at: Time,
    pub input: MeterInput,
    /// Of an [`Info`](MeterInput::Info), what the live meter answered.
    pub read: Option<MeterReading>,
}

/// What a meter answered: the runner's measurements and its capacity meter's
/// reading, as the schedulers take them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeterReading(pub(crate) UploadInfo);

/// A [`MeterReading`]'s values, to keep one and to make it again
/// ([`MeterReading::parts`], [`MeterReading::from_parts`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReadingParts {
    /// Data bytes written per second over the meter's window.
    pub rate: u64,
    /// The fractions of the window with data queued: any, ...
    pub busy: f64,
    /// ... for a peer whose link doesn't hold it back (`None`: `busy`), ...
    pub budget_busy: Option<f64>,
    /// ... any in the last 300 ms, and of those, pushes.
    pub busy_recent: f64,
    pub push_busy_recent: f64,
    pub hint: Option<u64>,
    /// What the node's other swarms commit, bytes per second.
    pub others: f64,
    pub queue_delay: Option<Duration>,
    pub latest_delay: Option<Duration>,
    /// The links' delivery rates summed, bytes per second.
    pub delivered: f64,
    pub capacity: CapacityParts,
}

/// What the capacity meter of a [`ReadingParts`] read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CapacityParts {
    /// The busy time's.
    Busy {
        latest_floor: Option<Duration>,
        drained: Option<f64>,
        draining: bool,
        written_peak: f64,
    },
    /// The uplink meter's.
    Uplink {
        capacity: Option<f64>,
        queue: bool,
        shown: bool,
    },
    /// The carried meter's.
    Carried { capacity: Option<f64>, queue: bool },
}

impl MeterReading {
    /// Its values.
    pub fn parts(&self) -> ReadingParts {
        // Destructured, so that a new value can't be left out.
        let UploadInfo {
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
            reading,
            // A test's meter, whose readings no replay makes again: the
            // parts are its busy time's, with the told figure as the hint.
            told: _,
            loop_reading: _,
        } = self.0;
        let capacity = match reading {
            CapacityReading::Busy(BusyReading {
                latest_floor,
                drained,
                draining,
                written_peak,
            }) => CapacityParts::Busy {
                latest_floor,
                drained,
                draining,
                written_peak,
            },
            CapacityReading::Uplink(UplinkReading {
                capacity,
                queue,
                shown,
            }) => CapacityParts::Uplink {
                capacity,
                queue,
                shown,
            },
            CapacityReading::Carried(CarriedReading { capacity, queue }) => {
                CapacityParts::Carried { capacity, queue }
            }
        };
        ReadingParts {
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
        }
    }

    /// The reading of these values.
    pub fn from_parts(p: ReadingParts) -> MeterReading {
        let reading = match p.capacity {
            CapacityParts::Busy {
                latest_floor,
                drained,
                draining,
                written_peak,
            } => CapacityReading::Busy(BusyReading {
                latest_floor,
                drained,
                draining,
                written_peak,
            }),
            CapacityParts::Uplink {
                capacity,
                queue,
                shown,
            } => CapacityReading::Uplink(UplinkReading {
                capacity,
                queue,
                shown,
            }),
            CapacityParts::Carried { capacity, queue } => {
                CapacityReading::Carried(CarriedReading { capacity, queue })
            }
        };
        MeterReading(UploadInfo {
            rate: p.rate,
            busy: p.busy,
            budget_busy: p.budget_busy,
            busy_recent: p.busy_recent,
            push_busy_recent: p.push_busy_recent,
            hint: p.hint,
            others: p.others,
            queue_delay: p.queue_delay,
            latest_delay: p.latest_delay,
            delivered: p.delivered,
            reading,
            told: false,
            loop_reading: None,
        })
    }

    /// The uplink meter answered.
    pub fn by_uplink(&self) -> bool {
        self.0.by_uplink()
    }

    /// The carried meter answered.
    pub fn by_carried(&self) -> bool {
        matches!(self.0.reading, CapacityReading::Carried(_))
    }

    /// The capacity a first wave takes, bytes per second.
    pub fn capacity(&self) -> Option<f64> {
        self.0.capacity()
    }

    /// The capacity a relay admits and sheds on.
    pub fn relay_capacity(&self) -> Option<f64> {
        self.0.relay_capacity()
    }

    /// The capacity a seed's measured budget follows, its window `cut` or not,
    /// over the busy time without what only links that hold their data back
    /// waited for.
    pub fn budget_capacity(&self, cut: bool) -> Option<f64> {
        self.0.for_budget().seed_capacity(cut)
    }

    /// Whether `other` answers the same, every value to the bit.
    pub fn same_bits(&self, other: &MeterReading) -> bool {
        let key = |r: &MeterReading| {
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
            let bits = |x: Option<f64>| x.map(f64::to_bits);
            let capacity = match capacity {
                CapacityParts::Busy {
                    latest_floor,
                    drained,
                    draining,
                    written_peak,
                } => (
                    PickedMeter::Busy,
                    bits(drained),
                    draining,
                    latest_floor,
                    written_peak.to_bits(),
                    false,
                ),
                CapacityParts::Uplink {
                    capacity,
                    queue,
                    shown,
                } => (PickedMeter::Uplink, bits(capacity), queue, None, 0, shown),
                CapacityParts::Carried { capacity, queue } => {
                    (PickedMeter::Carried, bits(capacity), queue, None, 0, false)
                }
            };
            (
                (rate, busy.to_bits(), bits(budget_busy)),
                (busy_recent.to_bits(), push_busy_recent.to_bits()),
                (hint, others.to_bits(), delivered.to_bits()),
                (queue_delay, latest_delay),
                capacity,
            )
        };
        key(self) == key(other)
    }
}

/// A meter fed a log's records, from the first: the node's own code.
#[derive(Debug)]
pub struct MeterReplay {
    upload: UploadMeter,
    /// It takes the meter the node picked.
    picks: bool,
}

impl MeterReplay {
    /// A replay of the meter the node had: it follows its picks, and reads
    /// what the node read.
    pub fn live() -> MeterReplay {
        MeterReplay {
            upload: UploadMeter::new(),
            picks: true,
        }
    }

    /// A replay of the busy time's meter throughout, whichever the node had:
    /// what that one would have read of the same inputs.
    pub fn busy() -> MeterReplay {
        MeterReplay {
            upload: UploadMeter::new(),
            picks: false,
        }
    }

    /// A replay of the uplink meter throughout, whichever the node had and
    /// whatever its roles: what [`uplink_capacity`](Self::uplink_capacity)
    /// would have read of the same inputs. It reads at a tick with an
    /// adaptive seed's budget alone.
    pub fn uplink() -> MeterReplay {
        let mut upload = UploadMeter::new();
        let start = MeterInput::Meter(MeterPick {
            meter: PickedMeter::Uplink,
            peers: Vec::new(),
        });
        upload.apply(Time::NIL, &start);
        MeterReplay {
            upload,
            picks: false,
        }
    }

    /// The uplink meter's capacity as last read, bytes per second; `None`
    /// where the replayed meter is the busy time's, or it has no reading.
    pub fn uplink_capacity(&mut self) -> Option<f64> {
        self.upload.uplink()?.reading().capacity
    }

    /// The carried meter's capacity after its latest tick, bytes per second;
    /// `None` where the replayed meter is another, or it has no reading.
    pub fn carried_capacity(&self) -> Option<f64> {
        self.upload.carried_capacity()
    }

    /// The inputs the replayed carried meter took, and their times; `None`
    /// where the replayed meter is another.
    #[cfg(test)]
    pub(crate) fn carried_taken(&self) -> Option<&[(Time, MeterInput)]> {
        self.upload.carried_taken()
    }

    /// Applies the next record; of an [`MeterInput::Info`] returns what this
    /// meter answers.
    pub fn apply(&mut self, r: &MeterRecord) -> Option<MeterReading> {
        if !self.picks && matches!(r.input, MeterInput::Meter(_)) {
            return None;
        }
        self.upload.apply(r.at, &r.input).map(MeterReading)
    }
}

/// The records kept for the driver.
#[derive(Debug)]
pub(crate) struct MeterLog {
    /// Bound: [`METER_LOG_CAP`].
    records: Vec<MeterRecord>,
    lost: u64,
    /// The latest time any record has had.
    latest: Time,
}

impl MeterLog {
    /// A log whose records without a time start at `latest`.
    pub(crate) fn new(latest: Time) -> MeterLog {
        MeterLog {
            records: Vec::new(),
            lost: 0,
            latest,
        }
    }

    /// Keeps a record of a call at `now`, or of one that got no time.
    pub(crate) fn keep(
        &mut self,
        now: Option<Time>,
        input: MeterInput,
        read: Option<MeterReading>,
    ) {
        if let Some(now) = now
            && (self.latest.is_nil() || now > self.latest)
        {
            self.latest = now;
        }
        let at = now.unwrap_or(self.latest);
        self.push(MeterRecord { at, input, read });
    }

    fn push(&mut self, r: MeterRecord) {
        if self.records.len() < METER_LOG_CAP {
            self.records.push(r);
        } else {
            self.lose(1);
        }
    }

    pub(crate) fn lose(&mut self, n: u64) {
        self.lost = self.lost.saturating_add(n);
    }

    /// Hands every record to `f`, and returns the count lost since the last
    /// drain.
    pub(crate) fn drain(&mut self, f: impl FnMut(MeterRecord)) -> u64 {
        self.records.drain(..).for_each(f);
        std::mem::take(&mut self.lost)
    }
}
