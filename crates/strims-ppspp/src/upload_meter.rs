// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The node's upload, for its push policy (it runs while any swarm is in
//! [`PushMode::Hybrid`](crate::PushMode::Hybrid)): what the runner measures
//! of it, and the one reading of what its uplink carries.
//!
//! # One meter
//!
//! A runner has one capacity meter at a time, of three that answer the same
//! questions, which the schedulers ask of `UploadInfo`. What it reads is what
//! the node says of itself ([`PushStats::upload_capacity`],
//! [`PushStats::seed_budget_capacity`]). The others aren't there: they are fed
//! nothing and nothing falls back to them.
//!
//! - **The busy time's** (`BusyMeter`) reads the bytes written over the time
//!   data was queued, bounded by what the node wrote lately and by what its
//!   links delivered under a queue. It reads a relay's, a seed's budget and a
//!   first wave apart, by the bound each takes.
//! - **The uplink meter** ([`crate::uplink_meter`], in a node its
//!   [`node`](crate::uplink_meter::node) module's) has one reading for all,
//!   which no growth bounds, and which a first wave takes only where it shows
//!   the uplink (`shown`).
//! - **The carried meter** (the candidate meter [`CARRIED`] names) has one
//!   reading for all and for every node, whatever its roles and swarms, of
//!   what its links were shown to have carried, how fast its children read
//!   what it pushed them, and a copy of each swarm it is in until the uplink
//!   showed its ceiling.
//!
//! # Which meter a node has
//!
//! With [`UploadMeterKind::Main`] the busy time's. With
//! [`UploadMeterKind::Uplink`] it goes by the node's role:
//!
//! | The node's hybrid swarms | Meter |
//! |---|---|
//! | One, which it seeds and whose copies it allocates | the uplink meter, unless it's blind (below) |
//! | One, which it seeds and where it admits (`SeedAllocation::Admission`) | the busy time's |
//! | One, which it watches and relays | the busy time's |
//! | Two or more, whatever they are | the busy time's |
//! | None | the busy time's, which nothing asks |
//!
//! [`UploadMeterKind::Told`], a test's, has the busy time's whatever the role,
//! and answers every question of a capacity with the hint as it stands.
//!
//! [`UploadMeterKind::Carried`] has the carried meter whatever the node's
//! swarms, none among them, from the kind on: it is made as the kind is set,
//! and neither a swarm that comes or goes nor what the driver reads makes
//! another. Its one reading answers every question below, of a relay's
//! admission and shedding, a seed's budget, a first wave and what the node
//! says of itself, at most the hint as the uplink meter's is, and without a
//! reading each does as before anything was read. A node's swarms share the
//! one reading as they share any meter's: each budget's room is the capacity
//! at the budget's share ([`ALLOC_UTILIZATION`] at margin 1, as the runner
//! sets it, [`crate::Runner::set_utilization_margin`]) less what the node's
//! other swarms commit
//! (`others`, their subscriptions at their stream rates), and a relay's
//! admission and shedding count those beside its own. A queue stands
//! (`queue_stands`) as the busy time's meter reads one, by the links'
//! queueing delay at the latest tick, which all share (below). It is handed
//! every input as the meter log keeps it, log or not, those of a link for a
//! peer the runner has, each as a candidate is ([`Delivered`]), and read after
//! each tick as a replay of the log reads it, so a run's readings are a
//! replay's to the bit: a log turned on at a node that has it keeps the pick
//! first, so that the carried meter a replay makes there takes the hint that
//! follows, as the node's does. Its driver reads every link's levels it can,
//! every tick, and its PUSH_READs are on ([`Runner::set_push_read`]).
//!
//! The uplink meter's program goes by what one budget pays for, whoever takes
//! it, and by units that leave the node in a burst. A seed that allocates has
//! both. A relay has no budget: what its admission pays for is what it has
//! accepted, which goes as its children do; it forwards a unit as its own
//! parents' pushes come, so a child's read span is of what it was fed at, and it
//! hears of few, as a child reports to a parent of two or more of its streams.
//! Of several budgets that share an uplink each pays for what the others'
//! children leave of it, and a hold of their sum would raise them all with
//! nothing read.
//!
//! The swarms' options decide, and a seed's pin doesn't
//! ([`LegacyMut::pin_seed_allocation`]): a pinned seed decides nothing by a
//! reading. What children send their parents doesn't go by the meter either: a
//! relay of a run with PUSH_READs on gets them, keeps the last few
//! ([`crate::push_read`]'s bounds), and nothing but the carried meter reads
//! them.
//!
//! The pick is made again as a swarm comes or goes, as the kind is set
//! ([`Runner::set_upload_meter`]) or whether the driver reads its links
//! ([`Runner::set_reads_unsent`]), and at the ticks at which a link's word or
//! time alone can change it. Where it falls on another meter, that one is new
//! and starts blank, whatever the node carries by then, and a seed's measured
//! budget, which any may start under, pays for the copies in effect and no
//! more, uncut, until a check measures it by the meter there is:
//!
//! - The busy time's has seen no queue and no write rate but the present one.
//!   It reads at once, as what all share (below) goes on, and the next check
//!   measures.
//! - The uplink meter has no reading before its first, and has seen no byte,
//!   unit or unsent level of before. A check measures once it was there for
//!   [`ALLOC_MEASURE`](crate::swarm_controller::legacy::scheduler_peer::push::seed::ALLOC_MEASURE),
//!   as long as a first one waits. (The store rate's own wait is over once.) So
//!   does a carried meter that a kind set later makes.
//! - An uplink meter that the node lost it has again [`RETURN_AFTER`] of having
//!   its role, and links that tell, without a break. A young one reads the hold
//!   of the copies in effect, so a budget whose checks found only such would stay
//!   there; a node whose role flips sooner goes by the busy time's. (What the
//!   driver sets, the kind and what it reads, counts at once.)
//!
//! # A node that can be blind
//!
//! The uplink meter goes by what its links tell: what their transports hold
//! unsent (their *levels*), which the driver reads, and how their children read
//! what they were pushed (PUSH_READs). Told neither, its program would read four
//! times what the node carried, whatever its uplink does, and it gives no reading
//! instead ([`uplink_meter::node`](crate::uplink_meter::node), "Where it is
//! blind"). A seed without one has its window alone to hold its copies (below),
//! which fills the uplink, and falls far behind: that is no meter to have.
//!
//! - **Whether there are levels** is the driver's and goes by the transport. A
//!   browser reads all of its links' (a WebSocket's and a data channel's
//!   `bufferedAmount`). A native node reads its data channels' everywhere (its
//!   endpoint's) and a TCP or WebSocket link's on Linux alone (`tcp_info`, by a
//!   netlink socket), where the kernel opens the probes their sockets; not on
//!   Android, as on no other platform. A sim's nodes read theirs where it models
//!   send buffers. The driver says which by
//!   [`Runner::set_reads_unsent`]: whether it reads *every* link that it makes.
//! - **Where it does** the role alone picks. The meter is blind until its first
//!   link's first level, a tick later, and while it has no link. (A Linux kernel
//!   that opens the sockets and answers none of them, built without
//!   `inet_diag`, is taken to read: a seed on one is blind until a report.)
//! - **Where it doesn't**, some links may tell and others not (a data channel's
//!   level, a child's report), and none of them has at the start. The node is
//!   blind unless a peer it has now told it something in the last [`SENSED_FOR`]:
//!   the driver read its link's level, or a PUSH_READ of a unit pushed to it was
//!   taken. While it is, it has the busy time's meter, and from a tick after one
//!   tells on the uplink meter. So a seed of TCP and WebSocket links alone whose
//!   units no one reports (of one chunk, or of one stream) has the busy time's
//!   throughout, and one whose children report has that for the first second or
//!   so of its stream, which its first wave is of. One meter runs at a time, so
//!   the switch costs what any does (above): the uplink meter starts blank, has
//!   no reading until a unit pushed since is reported, and the budget waits. An
//!   uplink meter that nothing tells any more is lost within [`SENSED_FOR`].
//! - **A lying neighbour** that is pushed to can report a unit of a blind node's,
//!   and it then has the uplink meter, with that one's word alone, while it goes
//!   on reporting: at most four times what the node carried
//!   ([`uplink_meter::node`](crate::uplink_meter::node), "A neighbour that
//!   lies"). Where it stops, the node has the busy time's again and the other
//!   [`RETURN_AFTER`] of the next report at the earliest.
//!
//! # What asks
//!
//! A seed that allocates, of any meter:
//!
//! | What | Asks for | Without a reading |
//! |---|---|---|
//! | Its measured budget, at its check | `seed_capacity` | it isn't measured, or stays as it was; the window alone holds the copies |
//! | Its first wave, at a request | `capacity`, and whether it is `shown` | neither a wave nor a ramp: the window's one copy |
//! | The first wave's ramp | `capacity` | the neighbours and the links' queue alone bound the copies |
//! | The window's cap before the budget is measured | `capacity` | the neighbours |
//! | A holder's spill, which waits while the uplink is full | `queue_stands` | none stands |
//!
//! `capacity` is the first wave's, of a seed whose budget isn't measured. Until
//! the meter shows the uplink (`shown`: the busy time's once that was busy, the
//! uplink meter once it reads units or a queue) it is of the rate written while
//! data was queued (`while_busy`), which those two share: it sizes no wave, as
//! it over-reads whatever buffers below the runner take, and bounds the ramp, as
//! it never under-reads a load it saw, however briefly. The uplink meter's own
//! reading bounds nothing then. It is four times what the node carried over two
//! seconds, for most of which it may have had nothing to send, or what the
//! copies it has cost. From there on it is the meter's. (A window that goes by
//! no waits, `SeedQos::Equal`'s, stays as it is while an uplink meter shows
//! nothing.) The carried meter's is its reading, which shows the uplink, as
//! every question takes it, and the hint before one.
//!
//! The first two share that rate, not all that becomes of it:
//!
//! - The busy time's is at most what the links delivered under a queue
//!   (`drained`) once one stood, and while one stands that; the uplink meter's,
//!   until it is shown, has no such bound, as a queue it reads shows it.
//! - With a capacity that the driver knows (the hint), the busy time's is the
//!   least of the two once the uplink was busy half of the time, and until then
//!   the hint. The uplink meter's, until it is shown, is the hint, however busy
//!   the runner: a busy runner shows nothing of it.
//!
//! A relay and a seed that admits, so of the busy time's meter or the carried
//! meter:
//!
//! | What | Asks for | Without a reading |
//! |---|---|---|
//! | Admission | `relay_capacity` | [`UNMEASURED_FANOUT`](crate::swarm_controller::legacy::scheduler_peer::push::UNMEASURED_FANOUT) subscribers an interior stream |
//! | Shedding, once the uplink is busy | `relay_capacity` | nothing is shed |
//!
//! And the tap and `PushStats` of any node: `relay_capacity`, 0 without a
//! reading.
//!
//! The capacity the driver knows (the hint) is the reading where there is
//! none, and bounds it where there is one: a node's own limit is nothing the
//! uplink shows. The busy time's meter takes the hint over its own reading
//! until that shows a saturated link below it; of the uplink meter and the
//! carried meter every question takes the least of the two, as a reading of a
//! link that isn't full is no lower bound.
//!
//! # Without a reading
//!
//! Without one and without a hint each does as it does before anything was
//! read, whichever meter runs. An uplink meter that has read can stop: it is
//! blind once none of the links it has could tell it anything. Keeping the
//! budget there is is then right, since nothing says that the uplink changed,
//! and what keeps the seed from taking on more is what its own queues show: the
//! pushes' waits, which the window follows with
//! [`SeedQos::ByAllocation`](crate::SeedQos::ByAllocation), down to one copy
//! while the uplink is busy. A seed that is blind from its start and knows no
//! capacity measures no budget: its first wave ramps as its links' queue lets
//! it, and its copies then grow as its pushes keep up. With
//! [`SeedQos::Equal`](crate::SeedQos::Equal), whose waits tell nothing of the
//! copies, it keeps those the ramp left it with. That holds for a tick or a
//! second or two, as a meter starts: a node that nothing tells has the busy
//! time's ("A node that can be blind").
//!
//! # What all share
//!
//! These are measurements, no estimates of the capacity, and the runner makes
//! them whichever meter runs: the rate written; the time data and pushes were
//! queued, in all and leaving out links that hold theirs back, and the rate over
//! that time (`while_busy`), whose bounds make the busy time's meter; the links'
//! queueing delay, recent and latest; what they delivered, summed (the
//! driver's path measure, which a ramp that overshot falls back to: what the
//! links carried, not what they could); the other swarms' pushes. Shedding
//! and the window's halving wait for a busy uplink, a relay's held HAVEs and the
//! ramp's steps go by the latest round trips.
//!
//! [`Delivered`]: crate::candidate_meter::input::Delivered
//! [`Runner::set_push_read`]: crate::Runner::set_push_read
//! [`Runner::set_upload_meter`]: crate::Runner::set_upload_meter
//! [`Runner::set_reads_unsent`]: crate::Runner::set_reads_unsent
//! [`LegacyMut::pin_seed_allocation`]: crate::LegacyMut::pin_seed_allocation
//! [`PushStats::upload_capacity`]: crate::PushStats::upload_capacity
//! [`PushStats::seed_budget_capacity`]: crate::PushStats::seed_budget_capacity

use std::collections::VecDeque;

use strims_base::path::{LATEST_MAX_AGE, PathReading, latest_excess};
use strims_base::stats::Sma;
use strims_base::time::{Duration, Time};

use crate::candidate_meter::input::Delivered;
use crate::candidate_meter::{CandidateMeter, registry};
use crate::loop_meter::{LoopMeter, LoopReading, PeerLinkInfo};
use crate::meter_log::{MeterInput, MeterLog, MeterPick, MeterReading, MeterRecord, PickedMeter};
use crate::push_read::{PushReadReport, UNIT_MAX_AGE};
use crate::queue_delay;
use crate::runner::PeerKey;
use crate::swarm_controller::legacy::scheduler_peer::push::seed::ALLOC_UTILIZATION;
use crate::uplink_meter::node::NodeMeter;
use crate::uplink_meter::node::SeedLoad;

/// Which capacity meter a runner has, by its role
/// ([`crate::Runner::set_upload_meter`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UploadMeterKind {
    /// The busy time's, whatever the role: bytes written over the time data was
    /// queued, bounded by what the node wrote lately and its links delivered
    /// under a queue.
    #[default]
    Main,
    /// The [uplink meter](crate::uplink_meter), which takes PUSH_READs
    /// ([`crate::Runner::set_push_read`]), while the node allocates the copies
    /// of its one hybrid swarm and isn't blind, and otherwise the busy time's
    /// (the [module docs](self), "Which meter a node has"). Experimental:
    /// [`crate::uplink_meter::node`] says what its readings go by and what that
    /// risks.
    Uplink,
    /// The carried meter (the candidate meter [`CARRIED`] names), whatever the
    /// role: the uplink's capacity from what the node's links were shown to
    /// have carried, from how fast its children read what it pushed them
    /// (PUSH_READs, [`crate::Runner::set_push_read`]), and from a copy of each
    /// swarm it is in until the uplink showed its ceiling. Its one reading
    /// answers every question of a capacity (the [module docs](self), "Which
    /// meter a node has"). Experimental.
    Carried,
    /// Closed-loop meter ([`crate::loop_meter::LoopMeter`]) exposing verified
    /// carried capacity, corroborated shared-uplink congestion, and per-link
    /// stall isolation.
    Loop,
    /// For tests and sims alone: a meter with perfect knowledge, that of a
    /// driver which tells it. The capacity the driver knows
    /// ([`crate::Runner::set_upload_capacity`]) is the reading of every
    /// question of a capacity, however busy the uplink and whatever was
    /// measured: a first wave's, a seed's budget's, a relay's and what
    /// `PushStats` says. No growth bounds it, and a 0 is a capacity of
    /// nothing, not an unknown one. Without one there is no reading. The busy
    /// time's meter runs under it and says the rest (the busy times, the
    /// queueing delays, whether a queue stands). Set it before the capacity:
    /// of another kind a 0 is dropped.
    Told,
}

/// The busy fraction below which the busy time can't tell the capacity apart
/// from more: its estimate uses at least this.
pub(crate) const MIN_BUSY: f64 = 0.05;
/// The busy time's reading for a relay runs at most this many times the most
/// it wrote lately (at least [`RELAY_FLOOR`]) while its links show no queue ...
pub const RELAY_GROWTH: f64 = 4.0;
/// ... this many once their latest round trips stand [`QUEUE_FORMING`]
/// above their bases ...
pub const RELAY_GROWTH_FORMING: f64 = 1.5;
/// Its growth for an adaptive seed's budget while its links show no queue,
/// once the seed's window was cut.
pub const SEED_GROWTH: f64 = 1.5;
pub const QUEUE_FORMING: Duration = Duration::from_millis(10);
/// ... and no more than it wrote from [`QUEUE_FORMED`].
pub const QUEUE_FORMED: Duration = Duration::from_millis(25);
/// The write rate a relay's bound starts from while it has written less,
/// in bytes per second: a relay that has carried nothing yet still reads
/// enough for its first children.
pub const RELAY_FLOOR: f64 = 32_000.0;
/// The busy fraction from which the node's uplink reads as saturated. Below
/// it a known capacity stands over the busy time's reading, since a link that
/// isn't saturated shows only a lower bound.
pub(crate) const SATURATED_BUSY: f64 = 0.5;
/// The busy time's window ([`UploadInfo::busy`]), the budget's and the
/// bytes': [`BUSY_INTERVALS`] intervals of [`BUSY_INTERVAL`], the newest
/// filling.
const BUSY_INTERVAL: Duration = Duration::from_millis(100);
const BUSY_INTERVALS: usize = 20;
/// The least busy time an uplink busy throughout reads, at whatever phase
/// against the window's intervals it is read: the window holds the
/// [`BUSY_INTERVALS`] − 1 before the newest whole, and of the newest the
/// part gone by, so a reading just past an interval's start shows the busy
/// time of those alone, and only one at its end shows the whole window. A
/// busy fraction over this is one a saturated uplink reaches at some phases
/// and never at others. The runner reads at its tick, once an interval, at a
/// phase its first call set, before the tick accounts its own busy time: a
/// node whose calls between ticks are the ticks alone reads exactly this at
/// every phase, and one whose busy uplink writes between them reads this,
/// to within a write's gap over the window, at the phase that shows least.
pub const SATURATED_READING: f64 = (BUSY_INTERVALS - 1) as f64 / BUSY_INTERVALS as f64;

/// While a queue stands below the runner the uplink delivers all it can:
/// the links' delivery rates, which the driver measures from their probes'
/// echoes, sum to its capacity. A queue reads as standing at this delay.
const DRAIN_QUEUE: Duration = Duration::from_millis(50);
/// Without a standing queue since, the delivered rate is a floor: the
/// reading grows by this share of it per [`DRAIN_PROBE_PERIOD`], as BBR
/// probes for more bandwidth, until a queue stands again.
const DRAIN_PROBE: f64 = 0.25;
const DRAIN_PROBE_PERIOD: Duration = Duration::from_secs(10);
/// A queue that stands below the runner while nothing waited in it lately
/// and the node's links hold less than this of its own data (bytes in
/// flight beyond what their paths hold at their bases) isn't the node's:
/// a competing flow on its uplink, or its peers' queues on the echoes'
/// way back. Its links then delivered what the node had to send, not what
/// the uplink holds, so such a sample never lowers the reading, as BBR
/// takes an application-limited sample only when it raises its estimate.
/// A node that read its demand as its capacity paced its answers to it,
/// and its requesters timed out on it.
pub(crate) const APP_LIMITED_QUEUED: u64 = 16 * 1024;

/// How long a link that told the node something keeps it from being blind
/// ("A node that can be blind"). A child's report of a unit is taken up to
/// [`push_read`](crate::push_read)'s `UNIT_MAX_AGE` after its push: of a link
/// that told nothing for as long no unit of before can be told of any more.
pub const SENSED_FOR: Duration = UNIT_MAX_AGE;

/// How long a node that lost its uplink meter has to have had that one's role
/// and links again before it has one. Each starts blank, and a budget then
/// stays at its copies for
/// [`ALLOC_MEASURE`](crate::swarm_controller::legacy::scheduler_peer::push::seed::ALLOC_MEASURE)
/// and to the next check: of a node whose role keeps changing a fifth of the
/// time at most, and of one whose role changes sooner none.
pub const RETURN_AFTER: Duration = Duration::from_secs(10);

/// How long the least of the links' latest excesses counts
/// ([`BusyReading::latest_floor`]).
const LATEST_FLOOR_SPAN: Duration = Duration::SECOND;

/// How long the meter holds its largest write rate
/// ([`BusyReading::written_peak`]).
const PEAK_SPAN: Duration = Duration::from_secs(10);

/// Whether a delivered rate measured under a standing queue becomes the
/// meter's drained reading: while the node's own data waited (in the
/// runner lately, or [`APP_LIMITED_QUEUED`] below it), and otherwise only
/// when it raises the reading.
pub(crate) fn takes_drained(
    drained: Option<f64>,
    delivered: f64,
    waited: bool,
    own_queued: u64,
) -> bool {
    delivered > 0.0
        && (waited || own_queued >= APP_LIMITED_QUEUED || drained.is_some_and(|d| delivered >= d))
}

/// The node's upload as its schedulers take it: what the runner measured of
/// it, and its capacity meter's reading.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct UploadInfo {
    /// Data bytes written per second over the meter's window.
    pub(crate) rate: u64,
    /// The fraction of the window during which data was queued to send ...
    pub(crate) busy: f64,
    /// ... and for a peer whose link doesn't hold it back: what an
    /// adaptive seed's budget reads ([`for_budget`](Self::for_budget));
    /// `None`: `busy`.
    pub(crate) budget_busy: Option<f64>,
    /// ... and of the last 300 ms, and the fraction of those during which
    /// pushes were queued.
    pub(crate) busy_recent: f64,
    pub(crate) push_busy_recent: f64,
    /// The capacity the driver knows, in bytes per second.
    pub(crate) hint: Option<u64>,
    /// The push rate the node's other swarms commit (their subscriptions
    /// at their stream rates), in bytes per second: this swarm's
    /// admission, shedding and seed budget leave it room.
    pub(crate) others: f64,
    /// The queueing delay past the runner, from the driver's probes of
    /// the peers' links ([`crate::queue_delay`]); `None` with too few peers.
    pub(crate) queue_delay: Option<Duration>,
    /// The same from the links' latest round trips, which see a queue as
    /// it forms; `None` without fresh readings.
    pub(crate) latest_delay: Option<Duration>,
    /// Those links' delivery rates summed, in bytes per second: what they
    /// carried, which is what the uplink does while a queue stands below the
    /// runner.
    pub(crate) delivered: f64,
    /// What the node's capacity meter reads.
    pub(crate) reading: CapacityReading,
    /// The hint is the capacity, whoever asks ([`UploadMeterKind::Told`]).
    pub(crate) told: bool,
    /// Closed-loop reading when [`LoopMeter`] is active.
    pub(crate) loop_reading: Option<LoopReading>,
}

/// What a runner's one capacity meter reads, which `UploadInfo`'s questions
/// are answered from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum CapacityReading {
    Busy(BusyReading),
    Uplink(UplinkReading),
    Carried(CarriedReading),
}

impl Default for CapacityReading {
    fn default() -> Self {
        CapacityReading::Busy(BusyReading::default())
    }
}

/// What the busy time's meter goes by past the busy time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct BusyReading {
    /// The least [`UploadInfo::latest_delay`] of the last second: a queue
    /// that stands through the stream's bursts, where one round trip can read
    /// a path's jitter or a lossy hop's retransmission.
    pub(crate) latest_floor: Option<Duration>,
    /// The rate the uplink delivered at while a queue last stood below the
    /// runner (bytes per second), growing slowly since as a probe; `None`
    /// before one stood ...
    pub(crate) drained: Option<f64>,
    /// ... and whether one stands now.
    pub(crate) draining: bool,
    /// The largest write rate of the last few seconds, in bytes per
    /// second (held while it's newer than the meter's peak span).
    pub(crate) written_peak: f64,
}

/// What the uplink meter reads.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct UplinkReading {
    /// What the uplink carries, bytes per second; `None` before the first
    /// reading and while the meter is blind.
    pub(crate) capacity: Option<f64>,
    /// The program read a standing queue on the uplink, which it then reads
    /// by what it delivers.
    pub(crate) queue: bool,
    /// The capacity is of what the units or a queue read, not of what is
    /// believed without their word ([`Trace::shown`](crate::uplink_meter::program::Trace)).
    pub(crate) shown: bool,
}

/// What the carried meter reads, as of its latest tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct CarriedReading {
    /// What the uplink carries, bytes per second; `None` before a tick has a
    /// reading.
    pub(crate) capacity: Option<f64>,
    /// A queue stood below the runner at the latest tick, by the links'
    /// queueing delay, as the busy time's meter reads one (`draining`): the
    /// carried meter's reading is of a capacity alone.
    pub(crate) queue: bool,
}

impl UploadInfo {
    /// The reading an adaptive seed's budget takes: the busy time without
    /// the time data waited only for links that hold it back.
    pub(crate) fn for_budget(&self) -> UploadInfo {
        UploadInfo {
            busy: self.budget_busy.unwrap_or(self.busy),
            ..*self
        }
    }

    /// The upload capacity in bytes per second, as a first wave takes it.
    ///
    /// The busy time's: with the driver's hint, the hint, or less while the
    /// link is saturated (at least [`SATURATED_BUSY`]) at a lower rate.
    /// Without, the rate while busy: a link that is rarely busy has at least
    /// `rate / MIN_BUSY`. `None` before anything was sent and without a hint.
    ///
    /// The uplink meter's: its reading, at most the hint, where that is
    /// [`shown`](Self::shown), and else the hint, busy or not, or without one
    /// [`while_busy`], whatever the links delivered.
    ///
    /// The carried meter's: its reading, at most the hint, as every question
    /// of a capacity takes it; without one the hint.
    ///
    /// [`while_busy`]: Self::while_busy
    pub(crate) fn capacity(&self) -> Option<f64> {
        if self.by_uplink() && !self.shown() {
            return self.hint.map(|h| h as f64).or_else(|| self.while_busy());
        }
        self.read(|m| m.within(self, f64::INFINITY))
    }

    /// The rate written while data was queued, taken to be at least
    /// [`MIN_BUSY`] of the time: up to `1 / MIN_BUSY` times what the uplink
    /// carries, while buffers below the runner take writes at once, and no less
    /// than that of a load that the busy time saw. `None` before anything was
    /// sent. Both meters' measurement, which the busy time's bounds and weighs
    /// against the hint (`BusyReading::within`), and an uplink meter that shows
    /// nothing takes as it is, without a hint.
    fn while_busy(&self) -> Option<f64> {
        (self.rate > 0).then(|| self.rate as f64 / self.busy.max(MIN_BUSY))
    }

    /// The capacity a relay admits and sheds subscribers on.
    ///
    /// The busy time's: [`capacity`](Self::capacity), with its reading at most
    /// [`RELAY_GROWTH`] times the most the node wrote lately, less once its
    /// links show a queue forming.
    ///
    /// Buffers below the runner (vnic's link buffers, socket buffers, a
    /// data channel's buffered amount) take writes at once, a few hundred
    /// kilobytes across a relay's links, so its busy time reads next to
    /// nothing while its uplink is full and the reading runs to
    /// `rate / MIN_BUSY`, twenty times what it writes. A relay on a thin
    /// uplink took children for twice its uplink on that before its links
    /// showed a queue, and its trees fell apart. Bounding the reading by
    /// what the relay has carried lets it grow a few times per round of
    /// admissions, as slow start does, and stop once a queue forms: the
    /// links' latest round trips show one within a probe interval. A
    /// relay that has carried nothing yet starts from [`RELAY_FLOOR`].
    /// The driver's hint stands as it is, and so does the delivered rate
    /// under a standing queue. The seed's budget has its own ramp and
    /// window validation and its own bound
    /// ([`seed_capacity`](Self::seed_capacity)); its first wave takes the
    /// unbounded reading.
    pub(crate) fn relay_capacity(&self) -> Option<f64> {
        self.read(|m| m.bounded(self, self.latest_delay, RELAY_GROWTH))
    }

    /// The capacity an adaptive seed's measured budget follows, of a seed
    /// whose window was `cut` or not.
    ///
    /// The busy time's: [`relay_capacity`](Self::relay_capacity)'s bound, at
    /// most [`SEED_GROWTH`] once its window was `cut`, its growth read from
    /// [`BusyReading::latest_floor`]. Unbounded, the busy time's reading ran
    /// four to six times a seed's uplink (buffers below the runner take writes
    /// at once, and a bursty stream's queue drains between bursts, so the
    /// drained bound never formed), and a seed whose uplink halved shed its
    /// copies, idled, read its capacity high again and took them back. A single
    /// round trip reads jitter as a queue. The seed's window validation grows
    /// its copies on its own, and the least excess of a bursty seed's links
    /// reads no queue most of the time: at a relay's growth its budget swung
    /// from one copy to eleven and back within seconds after its uplink halved.
    /// Before the first cut it grows as a relay does, as slow start doubles
    /// until a loss: held to [`SEED_GROWTH`] from the start, seeds on lossy and
    /// far links never took the copies their uplinks paid for.
    pub(crate) fn seed_capacity(&self, cut: bool) -> Option<f64> {
        let most = if cut { SEED_GROWTH } else { RELAY_GROWTH };
        self.read(|m| m.bounded(self, m.latest_floor, most))
    }

    /// Whether the reading shows what the uplink carries, rather than what
    /// nothing has shown to be more, so that a first wave can be sized by it.
    ///
    /// The busy time's once the uplink was busy ([`SATURATED_BUSY`]): before,
    /// buffers below the runner hide the load. Those don't hide it from the
    /// uplink meter, and a busy runner doesn't show it: its reading does where
    /// it is of units that its children read, or of a queue. The carried
    /// meter's whenever it reads: its one reading answers every question, a
    /// first wave's too.
    pub(crate) fn shown(&self) -> bool {
        match &self.reading {
            CapacityReading::Busy(_) => self.busy >= SATURATED_BUSY,
            CapacityReading::Uplink(u) => u.shown,
            CapacityReading::Carried(c) => c.capacity.is_some(),
        }
    }

    /// Whether a queue stands on the node's uplink, as its meter reads one: the
    /// busy time's at this tick, as does the carried meter, or the program's at
    /// its latest reading.
    pub(crate) fn queue_stands(&self) -> bool {
        match &self.reading {
            CapacityReading::Busy(m) => m.draining,
            CapacityReading::Uplink(u) => u.queue,
            CapacityReading::Carried(c) => c.queue,
        }
    }

    /// Whether the node's meter is the uplink meter.
    pub(crate) fn by_uplink(&self) -> bool {
        matches!(&self.reading, CapacityReading::Uplink(_))
    }

    /// What the growth that bounds [`seed_capacity`](Self::seed_capacity) was
    /// read from; `None` where no growth bounds it.
    pub(crate) fn latest_floor(&self) -> Option<Duration> {
        match &self.reading {
            CapacityReading::Busy(m) => m.latest_floor,
            CapacityReading::Uplink(_) | CapacityReading::Carried(_) => None,
        }
    }

    /// Whether the node's meter starts blank where it is new: any but the busy
    /// time's, whose measurements are the runner's.
    pub(crate) fn starts_blank(&self) -> bool {
        !matches!(&self.reading, CapacityReading::Busy(_))
    }

    /// The node's meter's reading, with the capacity the driver knows: `busy`'s
    /// of the busy time's, which weighs the hint itself, or the uplink meter's
    /// or the carried meter's, the same whoever asks.
    fn read(&self, busy: impl FnOnce(&BusyReading) -> Option<f64>) -> Option<f64> {
        if self.told {
            return self.hint.map(|h| h as f64);
        }
        if let Some(lr) = self.loop_reading {
            return lr.capacity_bps;
        }
        let capacity = match &self.reading {
            CapacityReading::Busy(m) => return busy(m),
            CapacityReading::Uplink(u) => u.capacity,
            CapacityReading::Carried(c) => c.capacity,
        };
        match (capacity, self.hint.map(|h| h as f64)) {
            (Some(c), Some(h)) => Some(c.min(h)),
            (c, h) => c.or(h),
        }
    }
}

impl BusyReading {
    /// [`within`](Self::within) at most a growth over the most written
    /// lately: `most` while the queue `queue` reads none, less as it forms.
    fn bounded(&self, u: &UploadInfo, queue: Option<Duration>, most: f64) -> Option<f64> {
        let queue = queue.unwrap_or(Duration::ZERO);
        let growth = if queue < QUEUE_FORMING {
            most
        } else if queue < QUEUE_FORMED {
            RELAY_GROWTH_FORMING.min(most)
        } else {
            1.0
        };
        let wrote = self.written_peak.max(u.rate as f64).max(RELAY_FLOOR);
        self.within(u, growth * wrote)
    }

    /// The capacity with the busy time's reading at most `bound`.
    fn within(&self, u: &UploadInfo, bound: f64) -> Option<f64> {
        let measured = u.while_busy().map(|c| c.min(bound));
        match (measured, u.hint.map(|h| h as f64)) {
            (Some(m), Some(h)) if u.busy >= SATURATED_BUSY => Some(m.min(h)),
            (_, Some(h)) => Some(h),
            // Below the runner the data waits unseen by the busy time, which
            // reads many times the uplink while buffers take writes at once,
            // and next to nothing while the transport stalls. Under a
            // standing queue what the links deliver is the capacity; after
            // one it bounds the busy time's reading.
            (_, None) if self.draining => self.drained,
            (Some(m), None) => Some(self.drained.map_or(m, |d| m.min(d))),
            (None, None) => None,
        }
    }
}

/// The node's upload (see the [module docs](self)): bytes written, and the
/// time during which data was queued to send, with the meter that reads the
/// capacity.
///
/// An adaptive seed's budget goes by a second busy time, without the time
/// data was queued only for peers whose links hold it back: one child on a
/// narrow downlink, or one that reads slowly, would read as a full uplink
/// and cut every holder's copy. The rest of the scheduler reads the whole
/// busy time.
#[derive(Debug)]
pub(crate) struct UploadMeter {
    busy_since: Option<Time>,
    /// Busy nanoseconds; 2 s in 100 ms intervals ...
    busy: Sma,
    /// ... and the last 300 ms, and the last 300 ms during which pushes were
    /// queued.
    busy_recent: Sma,
    push_busy_recent: Sma,
    /// Since when pushes were queued, as `busy_since` for any data.
    push_since: Option<Time>,
    /// Busy nanoseconds with data queued for a peer whose link doesn't
    /// hold it back; the same window, and since when, as `busy_since`.
    budget_busy: Sma,
    budget_since: Option<Time>,
    /// Bytes written; the same window.
    bytes: Sma,
    /// The capacity the driver knows ([`crate::Runner::set_upload_capacity`]).
    hint: Option<u64>,
    /// The queueing delay at the last tick, and the links' latest excess
    /// then (their latest round trips, not their recent least).
    queue_delay: Option<Duration>,
    latest_delay: Option<Duration>,
    /// Scratch for the peers' excesses. Bound: one per peer.
    excesses: Vec<Duration>,
    /// The delivery rates of the links that `latest_delay` reads, summed.
    delivered: f64,
    kind: UploadMeterKind,
    /// The driver reads what the transport of every link holds unsent
    /// ([`crate::Runner::set_reads_unsent`]).
    reads_unsent: bool,
    /// The node allocates the copies of its one hybrid swarm, as last picked
    /// for.
    allocates: bool,
    /// The share of its capacity a seed's budget spends, which the uplink
    /// meter's reading holds the copies it pays for at
    /// ([`set_alloc`](Self::set_alloc)).
    alloc: f64,
    /// Since when the kind, the role and the links have been an uplink meter's
    /// (nil while they aren't), and whether the node's last one was lost, under
    /// this kind and driver.
    able_since: Time,
    lost: bool,
    capacity: CapacityMeter,
    /// Coupled closed-loop meter, active when the controller requests it or
    /// when `kind == UploadMeterKind::Loop`.
    loop_meter: Option<Box<LoopMeter>>,
    loop_coupled: bool,
    /// The latest time any input had: that of an input which gets none, as the
    /// log keeps it ([`MeterLog::keep`]), for the carried meter.
    latest: Time,
    /// The log of the inputs ([`crate::meter_log`]), while on.
    log: Option<Box<MeterLog>>,
    /// The meters made, the first among them: the busy time's, and the uplink
    /// meters; and the carried meters.
    #[cfg(test)]
    made: (u64, u64),
    #[cfg(test)]
    carried_made: u64,
}

/// The runner's one capacity meter.
#[derive(Debug)]
enum CapacityMeter {
    Busy(BusyMeter),
    Uplink(Box<NodeMeter>),
    Carried(Box<CarriedMeter>),
}

/// The name of the candidate meter ([`registry`]) that is the carried meter.
pub const CARRIED: &str = "upmeter";

/// The carried meter ([`UploadMeterKind::Carried`]): the candidate meter
/// [`CARRIED`], handed every input as a candidate is ([`Delivered`]), and
/// read after each tick, as a replay of its inputs by that name reads it.
struct CarriedMeter {
    meter: Box<dyn CandidateMeter + Send>,
    /// Its reading after the latest tick.
    capacity: Option<f64>,
    /// The inputs it took, and their times.
    #[cfg(test)]
    taken: Vec<(Time, MeterInput)>,
}

impl std::fmt::Debug for CarriedMeter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CarriedMeter")
            .field("capacity", &self.capacity)
            .finish_non_exhaustive()
    }
}

impl CarriedMeter {
    fn new() -> CarriedMeter {
        CarriedMeter {
            #[allow(clippy::expect_used)] // the registry names it
            meter: registry::candidate(CARRIED).expect("the carried meter is a candidate"),
            capacity: None,
            #[cfg(test)]
            taken: Vec::new(),
        }
    }

    /// Takes `input` at `at`, and after a tick reads.
    fn take(&mut self, at: Time, input: MeterInput) {
        let Some(input) = Delivered::new(input) else {
            return;
        };
        self.meter.input(at, &input);
        #[cfg(test)]
        self.taken.push((at, input.get().clone()));
        if matches!(input.get(), MeterInput::Tick(_)) {
            self.capacity = self.meter.reading(at);
        }
    }
}

/// The busy time's meter: bytes over busy time is the capacity, provided the
/// driver drains queued data as fast as the link allows. A driver that queues
/// data further on (a rate limit's burst, kernel socket buffers)
/// hides that time, and the reading runs high; one that holds a peer's data
/// back for that peer alone makes it read low. The driver's hint, when it
/// has one, bounds it. The queueing delay below the runner, from the
/// driver's measure of the peers' links ([`queue_delay`]), shows the time
/// those further queues hold data.
#[derive(Debug, Default)]
struct BusyMeter {
    /// The links' latest excess at each tick of the last
    /// [`LATEST_FLOOR_SPAN`]. Bound: the ticks of that span.
    latest_history: VecDeque<(Time, Duration)>,
    /// The links' delivery rates summed, at the last tick a queue stood
    /// below the runner (one of the node's own, or a sample that raises
    /// it: [`APP_LIMITED_QUEUED`]), and when ...
    drained: Option<(f64, Time)>,
    /// ... and whether one stood at the last tick.
    standing: bool,
    /// The largest write rate since it was set, and when: a newer one, or
    /// any once it is [`PEAK_SPAN`] old, replaces it.
    written_peak: Option<(f64, Time)>,
    /// The ticks and readings it was asked for.
    #[cfg(test)]
    uses: u64,
}

impl BusyMeter {
    /// The tick: the links' queueing delay, recent and latest, their
    /// readings, and the time data was queued.
    fn tick(
        &mut self,
        queue_delay: Option<Duration>,
        latest_delay: Option<Duration>,
        links: impl Iterator<Item = PathReading> + Clone,
        busy: &mut Sma,
        now: Time,
    ) {
        #[cfg(test)]
        {
            self.uses += 1;
        }
        if let Some(d) = latest_delay {
            self.latest_history.push_back((now, d));
        }
        while self
            .latest_history
            .front()
            .is_some_and(|&(t, _)| now - t > LATEST_FLOOR_SPAN)
        {
            self.latest_history.pop_front();
        }
        self.standing = queue_delay.is_some_and(|d| d >= DRAIN_QUEUE);
        if self.standing {
            let delivered: u64 = links.clone().filter_map(|r| r.rate).sum();
            let own: u64 = links.filter_map(|r| r.queued).sum();
            let waited = busy.rate(Duration::SECOND, now) > 0;
            let drained = self.drained.map(|(d, _)| d);
            if takes_drained(drained, delivered as f64, waited, own) {
                self.drained = Some((delivered as f64, now));
            }
        }
    }

    /// Its reading while the node writes `rate` bytes per second.
    fn reading(&mut self, rate: u64, now: Time) -> BusyReading {
        #[cfg(test)]
        {
            self.uses += 1;
        }
        match self.written_peak {
            Some((peak, at)) if now - at <= PEAK_SPAN && peak > rate as f64 => {}
            _ => self.written_peak = Some((rate as f64, now)),
        }
        BusyReading {
            latest_floor: self.latest_history.iter().map(|&(_, d)| d).min(),
            drained: self.drained.map(|(c, at)| {
                c * (1.0
                    + DRAIN_PROBE * (now - at).as_secs_f64() / DRAIN_PROBE_PERIOD.as_secs_f64())
            }),
            draining: self.standing && self.drained.is_some_and(|(_, at)| at == now),
            written_peak: self.written_peak.map_or(0.0, |(peak, _)| peak),
        }
    }
}

impl UploadMeter {
    pub(crate) fn new() -> UploadMeter {
        UploadMeter {
            busy_since: None,
            busy: Sma::new(BUSY_INTERVALS, BUSY_INTERVAL, Time::EPOCH),
            busy_recent: Sma::new(3, BUSY_INTERVAL, Time::EPOCH),
            push_busy_recent: Sma::new(3, BUSY_INTERVAL, Time::EPOCH),
            push_since: None,
            budget_busy: Sma::new(BUSY_INTERVALS, BUSY_INTERVAL, Time::EPOCH),
            budget_since: None,
            bytes: Sma::new(BUSY_INTERVALS, BUSY_INTERVAL, Time::EPOCH),
            hint: None,
            queue_delay: None,
            latest_delay: None,
            excesses: Vec::new(),
            delivered: 0.0,
            kind: UploadMeterKind::default(),
            reads_unsent: false,
            allocates: false,
            alloc: ALLOC_UTILIZATION,
            able_since: Time::NIL,
            lost: false,
            capacity: CapacityMeter::Busy(BusyMeter::default()),
            loop_meter: None,
            loop_coupled: false,
            latest: Time::NIL,
            log: None,
            #[cfg(test)]
            made: (1, 0),
            #[cfg(test)]
            carried_made: 0,
        }
    }

    /// The kind from the next [`pick`](Self::pick) on.
    pub(crate) fn set_kind(&mut self, kind: UploadMeterKind) {
        if kind != self.kind {
            self.kind = kind;
            self.lost = false;
            self.sync_loop_meter();
        }
    }

    /// Enables or disables the coupled [`LoopMeter`] requested by the
    /// controller.
    pub(crate) fn set_loop_coupled(&mut self, coupled: bool) {
        if coupled != self.loop_coupled {
            self.loop_coupled = coupled;
            self.sync_loop_meter();
        }
    }

    fn sync_loop_meter(&mut self) {
        let want = self.loop_coupled || self.kind == UploadMeterKind::Loop;
        if want {
            let m = self
                .loop_meter
                .get_or_insert_with(|| Box::new(LoopMeter::new()));
            m.set_told(self.kind == UploadMeterKind::Told);
            if self.hint.is_some() {
                m.input(self.latest, &MeterInput::Hint(self.hint));
            }
        } else {
            self.loop_meter = None;
        }
    }

    /// Copies the coupled loop meter's per-peer link table into `dst`.
    pub(crate) fn copy_peer_links(
        &self,
        now: Time,
        dst: &mut std::collections::BTreeMap<PeerKey, PeerLinkInfo>,
    ) {
        if let Some(m) = &self.loop_meter {
            m.write_peer_infos(now, dst);
        }
    }

    /// Whether the coupled loop meter is active.
    pub(crate) fn has_loop_meter(&self) -> bool {
        self.loop_meter.is_some()
    }

    /// Whether the driver reads every link's unsent bytes, from the next
    /// [`pick`](Self::pick) on.
    pub(crate) fn set_reads_unsent(&mut self, reads: bool) {
        if reads != self.reads_unsent {
            self.reads_unsent = reads;
            self.lost = false;
        }
    }

    /// The share of the capacity a seed's budget spends, the runner's
    /// ([`crate::Runner::set_utilization_margin`]), at which the uplink meter
    /// holds the copies the budget pays for: [`ALLOC_UTILIZATION`] at first.
    pub(crate) fn set_alloc(&mut self, alloc: f64) {
        self.alloc = alloc;
    }

    /// Makes the capacity meter the one of its kind at a node that `allocates`
    /// the copies of its one hybrid swarm, or doesn't, and whose driver reads
    /// every link's unsent bytes or one of whose links is `sensed`: a new one,
    /// of the links `peers`, if it is another, and then returns true. An
    /// uplink meter that the node lost it has again [`RETURN_AFTER`] of that,
    /// while a swarm it seeds adaptively (`seeds`) outlived the loss: one that
    /// comes after none is left has an allocator of its own, with no budget
    /// a young meter could hold, and takes the uplink meter at once. The kind
    /// [`UploadMeterKind::Carried`] has the carried meter whatever the rest.
    pub(crate) fn pick(
        &mut self,
        allocates: bool,
        seeds: bool,
        sensed: bool,
        peers: impl Iterator<Item = PeerKey>,
        now: Time,
    ) -> bool {
        self.allocates = allocates;
        let meter = if self.kind == UploadMeterKind::Carried {
            self.able_since = Time::NIL;
            PickedMeter::Carried
        } else {
            self.lost &= seeds;
            let able = self.wants_uplink() && (self.reads_unsent || sensed);
            if !able {
                self.able_since = Time::NIL;
            } else if self.able_since.is_nil() {
                self.able_since = now;
            }
            let back = !self.lost || now - self.able_since >= RETURN_AFTER;
            if able && (self.runs_uplink() || back) {
                PickedMeter::Uplink
            } else {
                PickedMeter::Busy
            }
        };
        if meter == self.picked() {
            return false;
        }
        self.lost = self.runs_uplink() && meter == PickedMeter::Busy && seeds;
        self.switch(meter, peers);
        true
    }

    /// The capacity meter there is.
    fn picked(&self) -> PickedMeter {
        match &self.capacity {
            CapacityMeter::Busy(_) => PickedMeter::Busy,
            CapacityMeter::Uplink(_) => PickedMeter::Uplink,
            CapacityMeter::Carried(_) => PickedMeter::Carried,
        }
    }

    /// Makes a new capacity meter: `meter`, an uplink meter of the links
    /// `peers`.
    fn switch(&mut self, meter: PickedMeter, peers: impl Iterator<Item = PeerKey>) {
        self.capacity = match meter {
            PickedMeter::Busy => CapacityMeter::Busy(BusyMeter::default()),
            PickedMeter::Uplink => CapacityMeter::Uplink(Box::new(NodeMeter::new(peers))),
            PickedMeter::Carried => CapacityMeter::Carried(Box::new(CarriedMeter::new())),
        };
        #[cfg(test)]
        {
            match meter {
                PickedMeter::Busy => self.made.0 += 1,
                PickedMeter::Uplink => self.made.1 += 1,
                PickedMeter::Carried => self.carried_made += 1,
            }
        }
    }

    // --- the inputs ([`crate::meter_log`]) --------------------------------

    /// Takes `input` at `now`, and keeps it if the log is on. Returns the
    /// reading a [`MeterInput::Info`] asks for.
    pub(crate) fn feed(&mut self, now: Time, input: MeterInput) -> Option<UploadInfo> {
        if self.latest.is_nil() || now > self.latest {
            self.latest = now;
        }
        let read = self.take(now, &input);
        self.hand(now, Some(now), input, read);
        read
    }

    /// [`feed`](Self::feed) of a call that gets no time: an input whose effect
    /// goes by none, or by one it carries. The carried meter takes it at the
    /// latest time of any input, as the log keeps it.
    pub(crate) fn feed_untimed(&mut self, input: MeterInput) {
        self.take(Time::NIL, &input);
        self.hand(self.latest, None, input, None);
    }

    /// Hands `input`, which the meter took, to the carried meter at `at`, where
    /// that is the node's, and keeps it, of the time `now` and with what it
    /// read, if the log is on.
    fn hand(&mut self, at: Time, now: Option<Time>, input: MeterInput, read: Option<UploadInfo>) {
        let UploadMeter { capacity, log, .. } = self;
        let carried = match capacity {
            CapacityMeter::Carried(m) => Some(m),
            CapacityMeter::Busy(_) | CapacityMeter::Uplink(_) => None,
        };
        match (carried, log) {
            (Some(m), Some(log)) => {
                m.take(at, input.clone());
                log.keep(now, input, read.map(MeterReading));
            }
            (Some(m), None) => m.take(at, input),
            (None, Some(log)) => log.keep(now, input, read.map(MeterReading)),
            (None, None) => {}
        }
    }

    /// Keeps a pick that [`pick`](Self::pick) made, of the links `peers`.
    pub(crate) fn log_pick(&mut self, peers: impl Iterator<Item = PeerKey>) {
        let meter = self.picked();
        if let Some(log) = &mut self.log {
            let peers = match meter {
                PickedMeter::Uplink => peers.collect(),
                PickedMeter::Busy | PickedMeter::Carried => Vec::new(),
            };
            log.keep(None, MeterInput::Meter(MeterPick { meter, peers }), None);
        }
    }

    /// What `input` does to the meter: all that a replay does. The carried
    /// meter takes it at `now`, the record's time.
    pub(crate) fn apply(&mut self, now: Time, input: &MeterInput) -> Option<UploadInfo> {
        let read = self.take(now, input);
        if let CapacityMeter::Carried(m) = &mut self.capacity {
            m.take(now, input.clone());
        }
        read
    }

    /// What `input` does to the meter but the carried meter.
    fn take(&mut self, now: Time, input: &MeterInput) -> Option<UploadInfo> {
        if let Some(lm) = &mut self.loop_meter {
            let at = if now.is_nil() { self.latest } else { now };
            lm.input(at, input);
        }
        match input {
            MeterInput::Hint(hint) => self.hint = *hint,
            MeterInput::Meter(pick) => self.switch(pick.meter, pick.peers.iter().copied()),
            &MeterInput::Wrote { bytes, .. } => self.wrote(bytes, now),
            &MeterInput::Queued {
                backlog,
                budget,
                pushes,
            } => self.observe(now, backlog, budget, pushes),
            MeterInput::Info => return Some(self.info(now)),
            MeterInput::Tick(t) => {
                let links = t.links.iter().copied();
                self.take_tick(now, links, &t.reports, t.seed_load());
            }
            MeterInput::PeerAdded(_)
            | MeterInput::PeerRemoved { .. }
            | MeterInput::Taken { .. }
            | MeterInput::Unsent { .. } => {
                if let Some(m) = self.uplink() {
                    m.apply(now, input);
                }
            }
            MeterInput::SwarmAdded { .. }
            | MeterInput::SwarmRemoved(_)
            | MeterInput::Received { .. }
            | MeterInput::Pushed { .. }
            | MeterInput::Link { .. }
            | MeterInput::Control { .. }
            | MeterInput::LinkWritten { .. } => {}
        }
        None
    }

    /// What a [`MeterInput::Tick`] does but to the carried meter, which takes it
    /// whole: of its values, the links' paths, the reports and the seed's budget
    /// are all the others take. A tick that is kept in no log, and that no
    /// carried meter takes, hands them here as the runner holds them.
    pub(crate) fn take_tick(
        &mut self,
        now: Time,
        links: impl Iterator<Item = (PeerKey, Option<PathReading>)> + Clone,
        reports: &[PushReadReport],
        load: Option<SeedLoad>,
    ) {
        self.tick(links.clone().filter_map(|(_, path)| path), now);
        let alloc = self.alloc;
        if let Some(m) = self.uplink() {
            m.tick(now, links, reports, load, alloc);
        }
    }

    /// Whether the log is on.
    pub(crate) fn logging(&self) -> bool {
        self.log.is_some()
    }

    /// Whether the meter takes every input, as the log keeps them: the log is
    /// on, or the carried meter is the node's.
    pub(crate) fn takes_all(&self) -> bool {
        self.logging() || self.runs_carried() || self.loop_meter.is_some()
    }

    /// Turns the log on or off. One turned on keeps first the meter of the
    /// links `peers` where that isn't the busy time's, then the hint, which the
    /// node's carried meter takes, and so the one a replay makes at that pick.
    /// One that missed what came before (`late`) counts that as lost.
    pub(crate) fn set_log(
        &mut self,
        on: bool,
        late: bool,
        now: Time,
        peers: impl Iterator<Item = PeerKey>,
    ) {
        if on == self.logging() {
            return;
        }
        self.log = on.then(|| Box::new(MeterLog::new(now)));
        if on {
            if self.picked() != PickedMeter::Busy {
                self.log_pick(peers);
            }
            self.feed_untimed(MeterInput::Hint(self.hint));
            if let Some(log) = self.log.as_mut().filter(|_| late) {
                log.lose(1);
            }
        }
    }

    /// Hands the log's records to `f`, and returns the count lost.
    pub(crate) fn drain_log(&mut self, f: impl FnMut(MeterRecord)) -> u64 {
        self.log.as_mut().map_or(0, |log| log.drain(f))
    }

    /// The uplink meter, where that is the node's.
    pub(crate) fn uplink(&mut self) -> Option<&mut NodeMeter> {
        match &mut self.capacity {
            CapacityMeter::Uplink(m) => Some(m),
            CapacityMeter::Busy(_) | CapacityMeter::Carried(_) => None,
        }
    }

    /// Whether the kind is [`UploadMeterKind::Told`].
    pub(crate) fn told(&self) -> bool {
        self.kind == UploadMeterKind::Told
    }

    pub(crate) fn runs_uplink(&self) -> bool {
        matches!(&self.capacity, CapacityMeter::Uplink(_))
    }

    pub(crate) fn runs_carried(&self) -> bool {
        matches!(&self.capacity, CapacityMeter::Carried(_))
    }

    /// The carried meter's reading after its latest tick; `None` where the
    /// meter is another, or it has no reading.
    pub(crate) fn carried_capacity(&self) -> Option<f64> {
        match &self.capacity {
            CapacityMeter::Carried(m) => m.capacity,
            CapacityMeter::Busy(_) | CapacityMeter::Uplink(_) => None,
        }
    }

    /// Whether the kind and the role are the uplink meter's.
    fn wants_uplink(&self) -> bool {
        self.kind == UploadMeterKind::Uplink && self.allocates
    }

    /// Whether the links' levels are to be read for the meter: the uplink
    /// meter reads them, or they pick it, or the carried meter reads them.
    pub(crate) fn wants_levels(&self) -> bool {
        (self.wants_uplink() && (self.runs_uplink() || !self.reads_unsent))
            || self.runs_carried()
            || self.loop_meter.is_some()
    }

    /// Whether the pick can fall otherwise with time alone: as the links tell
    /// something or stop, or as an uplink meter is due back.
    pub(crate) fn pends(&self) -> bool {
        self.wants_uplink() && !(self.runs_uplink() && self.reads_unsent)
    }

    /// What the meter reads before anything was.
    pub(crate) fn blank(&self) -> CapacityReading {
        match &self.capacity {
            CapacityMeter::Busy(_) => CapacityReading::Busy(BusyReading::default()),
            CapacityMeter::Uplink(_) => CapacityReading::Uplink(UplinkReading::default()),
            CapacityMeter::Carried(_) => CapacityReading::Carried(CarriedReading::default()),
        }
    }

    pub(crate) fn hint(&self) -> Option<u64> {
        self.hint
    }

    pub(crate) fn reads_unsent(&self) -> bool {
        self.reads_unsent
    }

    /// `bytes` were written.
    pub(crate) fn wrote(&mut self, bytes: u64, now: Time) {
        self.bytes.add(bytes, now);
    }

    /// The tick: takes the node's queueing delay from its peers' `links`.
    pub(crate) fn tick(&mut self, links: impl Iterator<Item = PathReading> + Clone, now: Time) {
        self.excesses.clear();
        self.excesses
            .extend(links.clone().filter_map(|r| r.excess()));
        self.queue_delay = queue_delay::aggregate(&mut self.excesses);
        self.latest_delay = latest_excess(links.clone(), now, &mut self.excesses);
        self.delivered = links
            .clone()
            .filter(|r| r.age(now) <= LATEST_MAX_AGE)
            .filter_map(|r| r.rate)
            .sum::<u64>() as f64;
        if let CapacityMeter::Busy(m) = &mut self.capacity {
            m.tick(
                self.queue_delay,
                self.latest_delay,
                links,
                &mut self.busy,
                now,
            );
        }
    }

    /// Accounts the time since the last call as busy if data was queued
    /// then, and records whether data is queued now (`budget`: for a peer
    /// whose link doesn't hold it back).
    pub(crate) fn observe(&mut self, now: Time, backlog: bool, budget: bool, pushes: bool) {
        if let Some(t) = self.busy_since {
            let d = (now - t).as_nanos();
            if d > 0 {
                self.busy.add(d as u64, now);
                self.busy_recent.add(d as u64, now);
            }
        }
        if let Some(t) = self.budget_since {
            let d = (now - t).as_nanos();
            if d > 0 {
                self.budget_busy.add(d as u64, now);
            }
        }
        self.budget_since = budget.then_some(now);
        if let Some(t) = self.push_since {
            let d = (now - t).as_nanos();
            if d > 0 {
                self.push_busy_recent.add(d as u64, now);
            }
        }
        self.busy_since = backlog.then_some(now);
        self.push_since = pushes.then_some(now);
    }

    /// The upload as the schedulers take it, none of it the other swarms'.
    pub(crate) fn info(&mut self, now: Time) -> UploadInfo {
        let busy = self.busy.rate(Duration::SECOND, now) as f64 / 1e9;
        let budget_busy = self.budget_busy.rate(Duration::SECOND, now) as f64 / 1e9;
        let busy_recent = self.busy_recent.rate(Duration::SECOND, now) as f64 / 1e9;
        let push_busy_recent = self.push_busy_recent.rate(Duration::SECOND, now) as f64 / 1e9;
        let rate = self.bytes.rate(Duration::SECOND, now);
        UploadInfo {
            rate,
            busy: busy.clamp(0.0, 1.0),
            budget_busy: Some(budget_busy.clamp(0.0, 1.0)),
            busy_recent: busy_recent.clamp(0.0, 1.0),
            push_busy_recent: push_busy_recent.clamp(0.0, 1.0),
            hint: self.hint,
            others: 0.0,
            queue_delay: self.queue_delay,
            latest_delay: self.latest_delay,
            delivered: self.delivered,
            told: self.kind == UploadMeterKind::Told,
            loop_reading: self.loop_meter.as_ref().map(|m| m.reading()),
            reading: match &mut self.capacity {
                CapacityMeter::Busy(m) => CapacityReading::Busy(m.reading(rate, now)),
                CapacityMeter::Uplink(m) => CapacityReading::Uplink(m.reading()),
                CapacityMeter::Carried(m) => CapacityReading::Carried(CarriedReading {
                    capacity: m.capacity,
                    queue: self.queue_delay.is_some_and(|d| d >= DRAIN_QUEUE),
                }),
            },
        }
    }

    /// The share of the capacity a seed's budget spends, as the runner set it.
    #[cfg(test)]
    pub(crate) fn alloc(&self) -> f64 {
        self.alloc
    }

    /// The meters made so far, the busy time's and uplink meters, and how often
    /// the one there is was used: the busy time's ticked and read, the uplink
    /// meter fed and read, the carried meter fed.
    #[cfg(test)]
    pub(crate) fn uses(&self) -> ((u64, u64), u64) {
        let uses = match &self.capacity {
            CapacityMeter::Busy(m) => m.uses,
            CapacityMeter::Uplink(m) => m.uses(),
            CapacityMeter::Carried(m) => m.taken.len() as u64,
        };
        (self.made, uses)
    }

    /// The carried meters made so far.
    #[cfg(test)]
    pub(crate) fn carried_made(&self) -> u64 {
        self.carried_made
    }

    /// The inputs the carried meter took, as it was handed them, and their
    /// times; `None` where the meter is another.
    #[cfg(test)]
    pub(crate) fn carried_taken(&self) -> Option<&[(Time, MeterInput)]> {
        match &self.capacity {
            CapacityMeter::Carried(m) => Some(&m.taken),
            CapacityMeter::Busy(_) | CapacityMeter::Uplink(_) => None,
        }
    }
}

#[cfg(test)]
#[path = "upload_meter_test.rs"]
mod tests;
