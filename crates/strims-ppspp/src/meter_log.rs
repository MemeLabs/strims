// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A node's meter inputs: all that its capacity meter is handed, and what a
//! meter of any role could read of the node, as values ([`MeterInput`]) that
//! can be logged and replayed.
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
//! [`PeerKey`] and a swarm its [`SwarmKey`], whose order a replay keeps.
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

use strims_base::path::PathReading;
use strims_base::time::{Duration, Time};

use crate::codec::Stream;
use crate::meter_obs::Class;
use crate::options::SeedAllocation;
use crate::push_read::PushReadReport;
use crate::runner::{FrameRead, PeerKey, SwarmKey};
use crate::uplink_meter::node::SeedLoad;
use crate::upload_meter::{BusyReading, CapacityReading, UplinkReading, UploadInfo, UploadMeter};

/// Records the log holds between drains; later ones are counted as lost, and
/// a log that lost any doesn't replay.
pub const METER_LOG_CAP: usize = 1 << 16;

/// One input, in the order the meter took it.
#[derive(Clone, Debug, PartialEq)]
pub enum MeterInput {
    /// The capacity the driver knows
    /// ([`Runner::set_upload_capacity`](crate::Runner::set_upload_capacity)).
    Hint(Option<u64>),
    /// The node picked another meter: the uplink meter, of the links `peers`
    /// in this order, or the busy time's, of which `peers` is empty. The new
    /// one starts blank.
    Meter { uplink: bool, peers: Vec<PeerKey> },
    /// A peer came.
    PeerAdded(PeerKey),
    /// A peer went. The runner's removal gets no time: its meter takes it at
    /// `clock`, that of the latest call that moved the runner's clock (a
    /// frame, a new peer, a tick), which may be before the record's
    /// [`at`](MeterRecord::at).
    PeerRemoved { peer: PeerKey, clock: Time },
    /// The kind of `peer`'s link, as the driver says
    /// ([`Runner::set_peer_link`](crate::Runner::set_peer_link)). No meter of
    /// the runner takes it.
    Link { peer: PeerKey, kind: MeterLinkKind },
    /// A swarm came, of [`PushMode::Hybrid`](crate::PushMode::Hybrid) or not.
    SwarmAdded { swarm: SwarmKey, hybrid: bool },
    /// A swarm went.
    SwarmRemoved(SwarmKey),
    /// A frame to `peer` took `bytes` of `class`: a push or an answer of
    /// `swarm`, a push being of its `unit`, or the channels' other messages,
    /// which are of several swarms at once and so have neither
    /// ([`Control`](Self::Control) tells them apart). The frame's header is in
    /// its first data, or in the control of a frame without any.
    Taken {
        peer: PeerKey,
        class: Class,
        bytes: u64,
        swarm: Option<SwarmKey>,
        unit: Option<u32>,
    },
    /// Of the control bytes of the frame being written to `peer`, `bytes` are
    /// `swarm`'s channel's. These precede the frame's
    /// [`Taken`](Self::Taken) of [`Class::Control`], which counts them again,
    /// with the frame's header if it has no data. No meter of the runner takes
    /// it.
    Control {
        peer: PeerKey,
        swarm: SwarmKey,
        bytes: u64,
    },
    /// The runner handed its driver a frame body of `bytes`, more than none,
    /// for `peer` (while any swarm is hybrid). The transport hasn't taken it yet
    /// ([`LinkWritten`](Self::LinkWritten)).
    Wrote { peer: PeerKey, bytes: u64 },
    /// The transport under `peer`'s link took `bytes` of the link into its
    /// send buffer, as the driver says
    /// ([`Runner::note_link_written`](crate::Runner::note_link_written)): a
    /// stream's writer finished a write, or an in-process data channel
    /// accepted one. They are the bytes of the vnic link in the node's own
    /// buffers, whoever's: of ppspp and of all else on it, with the link's
    /// framing. They aren't wire bytes, without the WebSocket's headers and
    /// pings, TLS, or SCTP and DTLS. Bytes taken before the runner has the
    /// peer aren't counted, nor a write that finishes after its removal. The
    /// record's [`at`](MeterRecord::at) is when the node hears of the write's
    /// completion. No meter of the runner takes it.
    LinkWritten { peer: PeerKey, bytes: u64 },
    /// Whether data is queued from now on: any the node would send, any for a
    /// peer whose link doesn't hold it back, and any push.
    Queued {
        backlog: bool,
        budget: bool,
        pushes: bool,
    },
    /// The schedulers asked the meter for its reading, which moves its
    /// windows.
    Info,
    /// What `peer`'s transport holds unsent, as the driver says.
    Unsent { peer: PeerKey, bytes: Option<u64> },
    /// The runner's tick, while any swarm is hybrid.
    Tick(Box<MeterTick>),
    /// A frame from `peer`, as the transport read it. No meter of the runner
    /// takes it.
    Received { peer: PeerKey, read: FrameRead },
    /// A chunk of a DATA message from `peer` in a hybrid swarm that may have
    /// been pushed: one the node has no request open for with it (`requested`
    /// false), or one of a stream it takes, or asks to take, from `peer`
    /// (`parent`). DATA doesn't say whether it is a push, so:
    ///
    /// - not `requested`: a push, or an answer that came after its request was
    ///   given up;
    /// - `requested` and `parent`: an answer, or a push that came after the
    ///   chunk was given up and asked of the parent.
    ///
    /// A push that comes after the stream was grafted away from the sender,
    /// its chunk asked of the sender again past its deadline, has a request
    /// open and no parent in it, so it isn't one: only its frame's
    /// [`Received`](Self::Received) tells of it.
    ///
    /// `stream` and `unit` ([`ReadUnit::unit`](crate::ReadUnit::unit)'s
    /// number) are the chunk's, and `bytes` what the message carried of it,
    /// without the trailing zeros it left out. It follows the
    /// [`Received`](Self::Received) of its frame, whether or not the data was
    /// new or verified. No meter of the runner takes it.
    Pushed {
        peer: PeerKey,
        swarm: SwarmKey,
        unit: u32,
        stream: Stream,
        bytes: u32,
        requested: bool,
        parent: bool,
    },
}

/// What carries a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeterLinkKind {
    Tcp,
    WebSocket,
    DataChannel,
    /// Anything else.
    Other,
}

/// What the runner's meter takes at a tick, and the node's facts then.
#[derive(Clone, Debug, PartialEq)]
pub struct MeterTick {
    /// Every peer's link, in the peers' order, as the driver measures it.
    pub links: Vec<(PeerKey, Option<PathReading>)>,
    /// The PUSH_READs taken since the tick before, as
    /// [`Runner::take_push_reads`](crate::Runner::take_push_reads) orders
    /// them. With the log off, only while the uplink meter runs.
    pub reports: Vec<PushReadReport>,
    /// The capacity the driver knows.
    pub hint: Option<u64>,
    /// The driver reads what every link's transport holds unsent.
    pub reads_unsent: bool,
    /// Every hybrid swarm that has channels, in the runner's order. With the
    /// log off, only while the uplink meter runs.
    pub swarms: Vec<SwarmFacts>,
    /// Those swarms' channels, by swarm. Empty with the log off.
    pub channels: Vec<ChannelFacts>,
}

impl MeterTick {
    /// What the uplink meter's program is told of the seed's budget: of the
    /// first swarm the node seeds and allocates by its own measurements, if
    /// any.
    pub(crate) fn seed_load(&self) -> Option<SeedLoad> {
        self.swarms.iter().find_map(SwarmFacts::seed_load)
    }
}

/// A hybrid swarm's facts at a tick.
#[derive(Clone, Debug, PartialEq)]
pub struct SwarmFacts {
    pub swarm: SwarmKey,
    /// The node seeds it.
    pub seed: bool,
    /// How it allocates what it seeds.
    pub allocation: SeedAllocation,
    /// The seed's allocation is pinned
    /// ([`Runner::pin_seed_allocation`](crate::Runner::pin_seed_allocation)).
    pub pinned: bool,
    pub streams: u16,
    /// What one subscriber of a stream costs, bytes per second, from the
    /// chunks stored in the last two seconds ...
    pub stream_rate: f64,
    /// ... and from all since the first; `None` before any.
    pub early_rate: Option<f64>,
    /// Since the first chunk was stored; zero before.
    pub elapsed: Duration,
    /// Channels whose handshake arrived.
    pub neighbours: usize,
    /// An adaptive seed's budget, from its first request or check.
    pub budget: Option<BudgetFacts>,
    /// The subscribers of each stream.
    pub children: Vec<usize>,
    /// The one stream a node that doesn't seed forwards.
    pub interior: Option<Stream>,
    /// The open parent of each stream.
    pub parents: Vec<Option<PeerKey>>,
    /// The push rate the subscriptions commit, bytes per second.
    pub committed: f64,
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

/// An adaptive seed's budget at a tick
/// ([`scheduler_peer::push::seed`](crate::scheduler_peer::push::seed)).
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
    /// The window was cut once, which bounds the busy time's growth.
    pub window_cut: bool,
    /// The stream rate (bytes per second) the budget was last set at.
    pub rate: f64,
    /// It pays for fewer copies than there are neighbours.
    pub binds: bool,
}

/// A hybrid swarm's channel at a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelFacts {
    pub peer: PeerKey,
    pub swarm: SwarmKey,
    /// The streams the peer takes from us ...
    pub takes: usize,
    /// ... and those we take from it.
    pub gives: usize,
    /// The swarm's data queued for the peer, in bytes (the queued bins' chunks
    /// at the swarm's chunk size): pushes ...
    pub queued_push_bytes: u64,
    /// ... and answers.
    pub queued_answer_bytes: u64,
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
        })
    }

    /// The uplink meter answered.
    pub fn by_uplink(&self) -> bool {
        self.0.by_uplink()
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
                    false,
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
                } => (true, bits(capacity), queue, None, 0, shown),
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

    /// Applies the next record; of an [`MeterInput::Info`] returns what this
    /// meter answers.
    pub fn apply(&mut self, r: &MeterRecord) -> Option<MeterReading> {
        if !self.picks && matches!(r.input, MeterInput::Meter { .. }) {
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
