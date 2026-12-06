// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The tap: what the runner and its schedulers decide that the wire
//! doesn't show, for a driver that captures a node's traffic.
//!
//! Off by default. While off, a decision costs one flag check and the
//! buffers hold no memory. While on, events go into buffers that keep
//! their capacity between drains, so after warm-up they don't allocate;
//! [`Runner::drain_tap`](crate::Runner::drain_tap) empties them. The tap
//! only observes: it draws no randomness and changes no state the
//! schedulers read.
//!
//! A decision carries the rule that made it and the numbers it compared,
//! as the scheduler had them. Rates are bytes per second, rounded down;
//! `None` is unknown.

use strims_base::time::{Duration, Time};
use strims_binmap::Bin;

use crate::codec::Stream;
use crate::runner::{PeerKey, SwarmKey};

/// Events a buffer holds between drains; later ones are counted as lost.
pub const TAP_CAP: usize = 4096;

/// What the tap reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TapLevel {
    #[default]
    Off,
    /// Peers, swarms and channels coming and going.
    Lifecycle,
    /// The lifecycle and every decision.
    All,
}

/// One event: what happened, in which swarm, about which peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TapEvent {
    pub swarm: Option<SwarmKey>,
    pub peer: Option<PeerKey>,
    pub kind: TapKind,
}

/// What happened. A chunk bin is a single chunk; a data bin may span
/// several. "The parent" is the peer pushing us a stream, "the child" the
/// peer we push one to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapKind {
    /// [`Runner::add_peer`](crate::Runner::add_peer).
    PeerAdded,
    /// [`Runner::remove_peer`](crate::Runner::remove_peer).
    PeerRemoved,
    /// [`Runner::add_swarm`](crate::Runner::add_swarm).
    SwarmAdded,
    /// [`Runner::remove_swarm`](crate::Runner::remove_swarm).
    SwarmRemoved,
    /// A channel started: the peer's frames carry `channel`, ours
    /// `peer_channel`.
    ChannelOpened {
        channel: u64,
        peer_channel: u64,
    },
    ChannelClosed,

    /// Data written to the peer: a push to a subscriber, or an answer to
    /// its request. `queued` is when a hybrid push was queued, or when the
    /// request arrived for an answer ([`Time::EPOCH`] when unknown).
    DataSent {
        bin: Bin,
        push: bool,
        queued: Time,
    },
    /// The peer's data queue was full, so the bin wasn't queued.
    DataRefused {
        bin: Bin,
        push: bool,
    },
    /// A queued bin was dropped unwritten: at write time, its integrity or
    /// data couldn't be written, or one chunk doesn't fit an empty frame;
    /// an answer, also once its bin starts before the store's window, or
    /// on arrival, its request's bin outside the window's span.
    DataDropped {
        bin: Bin,
        push: bool,
    },
    /// A push dropped for waiting too long since `queued`: at write time,
    /// or when a STREAM_REQUEST queues its chunk afresh.
    PushStale {
        bin: Bin,
        queued: Time,
    },
    /// A push dropped at write time: the child announced the chunk.
    PushSuppressed {
        bin: Bin,
    },
    /// A push dropped at write time: the child cancelled the chunk.
    PushCancelled {
        bin: Bin,
    },

    /// Data from the peer behind our window.
    DataStale {
        bin: Bin,
    },
    /// A chunk the parent pushed, first to arrive. `lag` is since we first
    /// learned of the chunk.
    PushHit {
        bin: Bin,
        lag: Duration,
    },
    /// A chunk the parent pushed after its deadline released it to pull.
    PushLate {
        bin: Bin,
        lag: Duration,
    },
    /// A push of a stream the peer isn't our parent for.
    PushUnsolicited {
        bin: Bin,
    },
    /// A chunk expected from the stream's parent (the event's peer, if it
    /// still is one) missed its `deadline` and went to pull. `first_seen`
    /// is when we first learned of it. `deadline` is the one the chunk was
    /// marked expected with: from when an announcement first took it past
    /// the newest chunk announced, the parent's push delay estimate then,
    /// rounded up to [`DEADLINE_GRANULARITY`]. A chunk the parent could
    /// still push before any other holder was expected to answer stayed
    /// expected past it, looked at again every [`RELEASE_RECHECK`] up to
    /// [`DEADLINE_MAX`] past its first sight, and went to pull at the event.
    /// `counted` is whether the miss counted against the open parent (the
    /// chunk is past its start); `lag` is that parent's estimate now.
    ///
    /// [`DEADLINE_GRANULARITY`]: crate::swarm_controller::legacy::scheduler_peer::push::DEADLINE_GRANULARITY
    /// [`RELEASE_RECHECK`]: crate::swarm_controller::legacy::scheduler_peer::push::RELEASE_RECHECK
    /// [`DEADLINE_MAX`]: crate::swarm_controller::legacy::scheduler_peer::push::DEADLINE_MAX
    PushMiss {
        bin: Bin,
        deadline: Time,
        first_seen: Time,
        counted: bool,
        lag: LagEstimate,
    },
    /// A request to the peer went unanswered past its timeout: it was sent
    /// at `requested`, with `timeout` to answer.
    RequestTimeout {
        bin: Bin,
        requested: Time,
        timeout: Duration,
    },
    /// A write cycle requested chunks of the peer ([`Request`](crate::codec::Request)).
    RequestRound(RequestRound),

    /// We cancelled the parent of `stream` for its misses.
    Pruned {
        stream: Stream,
        why: Prune,
    },
    /// The peer opened `stream` and became its parent, replacing `from`.
    Switched {
        stream: Stream,
        from: PeerKey,
    },
    /// The peer didn't open `stream` in time: we asked `waited` ago.
    OpenTimeout {
        stream: Stream,
        waited: Duration,
    },
    /// A parent check of `stream` weighed the candidates: the event's
    /// peer is the one it chose, if any.
    ParentChoice {
        stream: Stream,
        choice: ParentChoice,
    },
    /// The peer declined our request for `stream`.
    Declined {
        stream: Stream,
    },
    /// The parent of `stream` closed it.
    ShedBy {
        stream: Stream,
    },

    /// We accepted the child's request for `stream`.
    Admitted {
        stream: Stream,
        why: Admission,
    },
    /// We refused the child's request for `stream`.
    Rejected {
        stream: Stream,
        why: Admission,
    },
    /// We closed the child's subscription to `stream`: our uplink is
    /// saturated, a seed's budget no longer covers it, the child went
    /// silent, or it stopped holding a seed's copy.
    Shed {
        stream: Stream,
        why: Shed,
    },

    /// The seed gave the peer a copy to hold, or (`satellite`) streams
    /// spilled or released from other holders, with no copy of its own.
    HolderJoined {
        satellite: bool,
    },
    /// The seed took the peer's copy back. `copies` is the seed's copies
    /// then, and `rtt` the peer's smallest recent ping round trip. Its
    /// subscriptions close after it, each a [`TapKind::Shed`]
    /// ([`Shed::HolderLeft`]), but for a closed channel's, which end with
    /// it.
    HolderLeft {
        why: HolderLeft,
        copies: u64,
        rtt: Option<Duration>,
    },
    /// The seed barred the peer from holding a copy: it didn't announce
    /// what it was pushed.
    HolderSilent,
    /// The seed barred the peer from holding a copy: most of the
    /// `reporters` that named it as their parent saw it push nothing.
    HolderUnserved {
        reporters: u64,
    },
    /// The seed's budget, copies or streams per holder changed, or its
    /// first wave's ramp ended, by `cause`: subscriptions its measured
    /// upload pays for, copies and streams per holder; `stream_rate`, a
    /// subscriber's cost a check computed the budget from (`None` of
    /// another cause, which reads none), `early_rate`, the store rate since
    /// the first chunk that sizes the copies before the budget is measured
    /// ([`TapKind::SeedFirstWave`]'s), and the node's other swarms' push
    /// rate; `budget_capacity`, the capacity reading the latest check
    /// measured the budget from (`UploadInfo::seed_capacity` over
    /// `UploadInfo::for_budget`, as
    /// [`PushStats::seed_budget_capacity`](crate::PushStats::seed_budget_capacity)),
    /// `None` before the budget is measured; and `capacity`, the node's
    /// meter's reading as a first wave takes it (`UploadInfo::capacity`
    /// over `UploadInfo::for_budget`), which sizes the copies before the
    /// budget is measured. Of the busy time's meter the two differ: the
    /// budget's is bounded by what the seed wrote lately.
    SeedBudget {
        cause: BudgetCause,
        budget: u64,
        copies: u64,
        streams: u64,
        capacity: Option<u64>,
        budget_capacity: Option<u64>,
        stream_rate: Option<u64>,
        early_rate: Option<u64>,
        others: u64,
    },
    /// An adaptive seed sized its first wave: the `copies` that the
    /// capacity (as [`TapKind::SeedBudget`]'s), less the node's other swarms'
    /// push rate, pays for at the store rate since the first chunk
    /// (`early_rate`), at most one per neighbour.
    SeedFirstWave {
        capacity: u64,
        early_rate: u64,
        others: u64,
        neighbours: u64,
        copies: u64,
    },
    /// The runner's upload measurement as this swarm took it at a tick,
    /// when it changed.
    Upload(Upload),
    /// An adaptive seed's check: its window in copies, and of the holders
    /// pushed to since the last check, those behind.
    SeedWindow {
        copies: u64,
        pushed: u64,
        behind: u64,
    },
    /// The pace of the node's hybrid answers at a tick, when it changed:
    /// its rate in bytes per second, and the node's queueing delay below
    /// the runner it read ([`crate::swarm_controller::legacy::answer_gate`]).
    AnswerRate {
        rate: u64,
        reading: Option<Duration>,
    },

    /// Events dropped because a buffer filled between drains.
    Lost {
        count: u64,
    },
}

/// A push parent's delay estimate: mean, mean deviation and decaying
/// peak of its pushes' delay after a chunk was first seen, and the
/// deadline they give.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LagEstimate {
    pub mean: Duration,
    pub dev: Duration,
    pub peak: Duration,
    pub deadline: Duration,
}

/// The rule that decided a child's request for a stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AdmitRule {
    /// The child already takes the stream from us.
    #[default]
    Subscribed,
    /// A pin names the peers ([`LegacyMut::pin_seed_allocation`](crate::LegacyMut::pin_seed_allocation)).
    Pin,
    /// An adaptive seed: the peer holds a copy, with room for the stream.
    SeedHolder,
    /// An adaptive seed: the peer is barred from holding a copy.
    SeedBarred,
    /// An adaptive seed: every copy has a holder.
    SeedNoCopy,
    /// An adaptive seed: the peer holds its share of streams already.
    SeedStreamsHeld,
    /// No capacity measured yet, or no span of chunks stored to cost a
    /// subscriber by: at most
    /// [`UNMEASURED_FANOUT`](crate::swarm_controller::legacy::scheduler_peer::push::UNMEASURED_FANOUT)
    /// children of the interior stream.
    Unmeasured,
    /// The upload rate or the committed push rate, whichever is higher,
    /// plus a subscriber, against the capacity at the target.
    Measured,
    /// The peer announced nothing and sent nothing valid for
    /// [`SILENT`](crate::swarm_controller::legacy::scheduler_peer::push::SILENT).
    Silent,
}

/// What a decision on a child's request compared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Admission {
    pub rule: AdmitRule,
    /// The stream isn't the interior one: the extra target applies.
    pub extra: bool,
    /// The upload meter's rate; the push rate committed (our children at
    /// a subscriber's cost, plus the node's other swarms'); the other
    /// swarms' share of it; a subscriber's cost; the capacity estimate
    /// ([`Upload`]'s); and the utilization target, in thousandths to the
    /// nearest.
    pub upload_rate: u64,
    pub committed: u64,
    pub others: u64,
    pub stream_rate: u64,
    pub capacity: Option<u64>,
    pub target_permille: u64,
    /// The stream's subscribers before this one.
    pub stream_children: u64,
    /// An adaptive seed's holders and copies, the streams the peer holds,
    /// and the streams a holder may hold.
    pub holders: u64,
    pub copies: u64,
    pub held: u64,
    pub per_holder: u64,
}

/// Why a subscriber was closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shed {
    /// The uplink was busy at least the shed target of the time
    /// ([`UtilizationTargets::shed`](crate::swarm_controller::legacy::scheduler_peer::push::UtilizationTargets::shed),
    /// [`SHED_UTILIZATION`](crate::swarm_controller::legacy::scheduler_peer::push::SHED_UTILIZATION)
    /// at margin 1; `busy` in thousandths), and the committed push rate
    /// (`committed`, as [`Admission`]'s: our children at a subscriber's cost
    /// plus `others`, the node's other swarms' share of it) was over the
    /// interior target of `capacity` ([`Upload`]'s): `excess` is this swarm's
    /// share of the difference, and `count` the subscribers it closed for it.
    Saturated {
        busy: u64,
        committed: u64,
        others: u64,
        capacity: u64,
        excess: u64,
        count: u64,
    },
    /// An adaptive seed moved the stream between a holder whose link falls
    /// behind and the neighbour that took some of its streams: the peer
    /// closed keeps `room` streams.
    SeedBudget { room: u64 },
    /// The peer went silent
    /// ([`SILENT`](crate::swarm_controller::legacy::scheduler_peer::push::SILENT)).
    Silent,
    /// An adaptive seed took the peer's copy back: every subscription it
    /// had goes. The [`TapKind::HolderLeft`] just before says why.
    HolderLeft,
}

/// The rule that pruned a parent. The numbers are the subscription's when
/// it was pruned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prune {
    /// [`PRUNE_SILENT_MISSES`](crate::swarm_controller::legacy::scheduler_peer::push::PRUNE_SILENT_MISSES)
    /// misses since the last hit, and
    /// [`PRUNE_SILENCE`](crate::swarm_controller::legacy::scheduler_peer::push::PRUNE_SILENCE)
    /// since it.
    pub silent: bool,
    /// A miss rate over
    /// [`PRUNE_MISS_RATE`](crate::swarm_controller::legacy::scheduler_peer::push::PRUNE_MISS_RATE).
    pub lossy: bool,
    pub silent_misses: u64,
    /// Since the last hit (or the open); `None` before the parent opened.
    pub since_hit: Option<Duration>,
    /// The miss rate's moving average, in millionths.
    pub miss_rate_ppm: u64,
    /// Chunks expected from the parent, and its pushes measured.
    pub expected: u64,
    pub pushes: u64,
    /// The parent's age; `None` before it opened.
    pub age: Option<Duration>,
    pub lag: LagEstimate,
}

/// What changed an adaptive seed's budget or copies ([`TapKind::SeedBudget`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetCause {
    /// An allocation check.
    Check,
    /// A step of the first wave's ramp grew the copies.
    Ramp,
    /// The ramp ended at a queue below the runner, at the copies the links
    /// delivered.
    RampEnd,
    /// Another meter reads the capacity: a measured budget pays for the
    /// copies in effect, uncut, until a check measures it by that meter.
    Meter,
}

impl BudgetCause {
    /// Its name for a table: `check`, `ramp`, `ramp_end` or `meter`.
    pub fn name(self) -> &'static str {
        match self {
            BudgetCause::Check => "check",
            BudgetCause::Ramp => "ramp",
            BudgetCause::RampEnd => "ramp_end",
            BudgetCause::Meter => "meter",
        }
    }
}

/// Why an adaptive seed took a holder's copy back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HolderLeft {
    /// It didn't announce what it was pushed.
    Silent,
    /// Most reporters saw it push nothing.
    Unserved,
    /// The copies fell under the holders, and it was the farthest.
    PastCopies,
    /// It held a copy without a subscription past its grace.
    Idle,
    /// Its channel closed.
    Closed,
}

/// What a parent check did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParentAction {
    /// With no parent: asked the best candidate.
    Graft,
    /// With no parent: no candidate.
    None,
    /// A candidate beats the parent, one vote short of a switch.
    Vote,
    /// A candidate beat the parent at enough checks in a row: asked it.
    Switch,
    /// No candidate beats the parent any more: the votes start over.
    Reset,
}

impl ParentAction {
    /// Every action, in [`ParentAction::name`]'s order.
    pub const ALL: [ParentAction; 5] = [
        ParentAction::Graft,
        ParentAction::None,
        ParentAction::Vote,
        ParentAction::Switch,
        ParentAction::Reset,
    ];

    /// Its name for a table: `graft`, `none`, `vote`, `switch` or `reset`.
    pub fn name(self) -> &'static str {
        match self {
            ParentAction::Graft => "graft",
            ParentAction::None => "none",
            ParentAction::Vote => "vote",
            ParentAction::Switch => "switch",
            ParentAction::Reset => "reset",
        }
    }

    /// Whether the check asked its best candidate for the stream: a graft
    /// or a switch.
    pub fn asks(self) -> bool {
        matches!(self, ParentAction::Graft | ParentAction::Switch)
    }
}

/// A parent check's weighing of the candidates for a stream: those that
/// announced it within
/// [`CANDIDATE_FRESHNESS`](crate::swarm_controller::legacy::scheduler_peer::push::CANDIDATE_FRESHNESS),
/// by their mean announcement lag, the lowest first; and how many neighbours it
/// passed over and why. The parent itself isn't a candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParentChoice {
    pub action: ParentAction,
    /// The stream's open parent at the check: none at a graft or `None`.
    pub parent: Option<PeerKey>,
    pub best: Option<(PeerKey, Duration)>,
    pub runner_up: Option<(PeerKey, Duration)>,
    /// No handshake yet, or it chokes us.
    pub unready: u64,
    /// It takes the stream from us.
    pub subscriber: u64,
    /// Backed off after a prune, a decline or a timeout.
    pub backed_off: u64,
    /// It didn't announce the stream recently.
    pub stale: u64,
    /// It announced nothing of the stream we lacked recently: it may take
    /// the stream from us, through any chain.
    pub behind: u64,
    /// Checks in a row at which a candidate beat the parent.
    pub votes: u64,
    /// The parent's mean announcement lag and push delay, when measured.
    pub parent_have: Option<Duration>,
    pub parent_push: Option<Duration>,
}

/// A write cycle's requests to a peer: from the `floor` bin on, at most
/// what the request window has room for (`cap` less `in_flight`, bytes),
/// `room` under the outstanding requests' bound, and `fit` in the frame.
/// `candidates` is how many chunks it found to choose from, `requested`
/// how many it asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestRound {
    pub floor: Bin,
    pub cap: u64,
    pub in_flight: u64,
    pub room: u64,
    pub fit: u64,
    pub candidates: u64,
    pub requested: u64,
}

/// The upload measurement as a swarm takes it: the rate written, the busy
/// fraction in thousandths, the capacity estimate (the node's meter's, as
/// admission and shedding take it, `UploadInfo::relay_capacity`, as
/// [`PushStats::upload_capacity`](crate::PushStats::upload_capacity)), the
/// driver's hint, the node's other swarms' push rate and this swarm's, and
/// the queueing delay past the runner.
/// Its `committed` is this swarm's alone, where [`Admission`]'s adds `others`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Upload {
    pub rate: u64,
    pub busy: u64,
    pub capacity: Option<u64>,
    pub hint: Option<u64>,
    pub others: u64,
    pub committed: u64,
    pub queue_delay: Option<Duration>,
}

/// A buffer of events.
#[derive(Debug, Default)]
pub(crate) struct Tap {
    on: bool,
    /// Bound: [`TAP_CAP`].
    events: Vec<TapEvent>,
    lost: u64,
}

impl Tap {
    /// Whether events are recorded.
    #[inline]
    pub(crate) fn is_on(&self) -> bool {
        self.on
    }

    pub(crate) fn set(&mut self, on: bool) {
        if !on {
            *self = Tap::default();
        }
        self.on = on;
    }

    /// Records the event `f` makes, if on.
    #[inline]
    pub(crate) fn emit(
        &mut self,
        swarm: SwarmKey,
        peer: Option<PeerKey>,
        f: impl FnOnce() -> TapKind,
    ) {
        if self.on {
            self.push(TapEvent {
                swarm: Some(swarm),
                peer,
                kind: f(),
            });
        }
    }

    #[inline]
    pub(crate) fn push(&mut self, e: TapEvent) {
        if !self.on {
            return;
        }
        if self.events.len() < TAP_CAP {
            self.events.push(e);
        } else {
            self.lost = self.lost.saturating_add(1);
        }
    }

    /// Moves `other`'s events here, before it goes.
    pub(crate) fn absorb(&mut self, other: &mut Tap) {
        for e in other.events.drain(..) {
            self.push(e);
        }
        self.lost = self.lost.saturating_add(std::mem::take(&mut other.lost));
    }

    /// Hands every event to `f`, and returns the count lost.
    pub(crate) fn drain(&mut self, f: &mut impl FnMut(TapEvent)) -> u64 {
        for e in self.events.drain(..) {
            f(e);
        }
        std::mem::take(&mut self.lost)
    }
}
