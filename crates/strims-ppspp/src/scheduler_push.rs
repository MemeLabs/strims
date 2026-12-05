// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The push/pull hybrid ([`PushMode::Hybrid`]): per-stream push trees
//! over the pull scheduler, after Plumtree and Thicket.
//!
//! Pull stays the backbone and the repair path. A parent can cost a child
//! time but never data: a dead, slow, overloaded or malicious parent delays
//! the chunks it was expected to push by at most [`DEADLINE_MAX`] before
//! pull takes them back, and its misses remove it. Chunk `i` belongs to
//! stream `i % stream_count`, so each stream is a 1/`stream_count` slice of
//! the rate with a tree of its own.
//!
//! # Child side
//!
//! A subscription to a *parent* (STREAM_REQUEST, answered by STREAM_OPEN)
//! is a standing request for every later chunk of the stream, held under a
//! lease of per-chunk deadlines.
//!
//! - **Expected chunks.** When anyone announces past the newest announced
//!   chunk, the chunks of streams with an open parent that we neither have
//!   nor requested, from the parent's start on, are marked requested (so
//!   pull leaves them alone) with a deadline. A chunk whose deadline passes
//!   goes back to pull once pull is expected to win (below), counts as a
//!   miss against the parent, and is cancelled at the parent (CANCEL),
//!   which then drops its push if it hasn't sent it. Pull leaves it to the
//!   other channels for `REQUEST_BACKOFF`: the parent's answer would queue
//!   behind its pushes.
//! - **Late pushes.** The parent may still push a chunk until
//!   [`DEADLINE_MAX`] past its first announcement, and a repair that comes
//!   after the push only adds load. So while no other holder is expected
//!   to answer before then (by its mean answer time,
//!   [`crate::route::AnswerTime`]; a holder not yet timed counts as quick),
//!   a chunk past its deadline stays expected, looked at again every
//!   [`RELEASE_RECHECK`].
//! - **Deadlines** run from when anyone first announced the chunk, and come
//!   from the parent's push delay (see [`DEADLINE_K`] to
//!   [`DEADLINE_GRANULARITY`]). Pushes leave in munro bursts, so the delay
//!   is a sawtooth whose top a mean and deviation underestimate: the
//!   estimate tracks a decaying peak. A new parent's estimate starts from
//!   its announcement lag, so a parent deep in the tree doesn't miss its
//!   whole first munro.
//! - **Graft.** Every [`PARENT_CHECK_INTERVAL`], once the read position is
//!   set, a stream without a parent asks the candidate with the lowest
//!   announcement lag (how long after the first announcement anywhere its
//!   HAVEs arrive), from the first chunk after everything we have or have
//!   seen announced. A candidate has a handshake, doesn't choke us, isn't
//!   backed off for the stream, isn't our own subscriber for it,
//!   announced it within [`CANDIDATE_FRESHNESS`], and announced the newest
//!   chunk of it we hold, or a newer one, before we held it: a peer our
//!   pushes feed, directly or through a chain, has nothing of the stream
//!   before we do, so it is never a candidate and no push loop closes. The
//!   test moves with the stream, not time: a peer that was ahead of us and
//!   came to take the stream from us drops out at the next chunk we take
//!   in from anyone else, and it holds while the stream stalls. Only our
//!   own holdings decide: a
//!   peer that announces what it doesn't hold to look ahead is grafted and
//!   then pruned as any parent that doesn't push. One fed by pull from
//!   elsewhere can be ahead of us while its chain of parents passes
//!   through us; its parent's pushes then come after its pulls, and it
//!   prunes that parent. The seed never subscribes: it has every chunk
//!   first. While a stream has no open parent, every neighbour announces
//!   to us at the prompt pace (below), so the lags compared are true.
//! - **Switch.** A candidate that beats the parent at [`SWITCH_CHECKS`]
//!   checks in a row, outside [`SWITCH_HOLD`] after the parent opened, is
//!   grafted; the old parent is cancelled only once the new one opens.
//!   Beating means announcing the stream sooner than the parent announces
//!   it ([`SWITCH_MARGIN`]), or sooner than the parent's pushes arrive
//!   ([`SLOW_PARENT_MARGIN`]). Announcements are compared with
//!   announcements: a parent's pushes queue behind its other children's,
//!   and a bystander's HAVEs don't. The parent and the candidates near
//!   enough to beat it announce at the prompt pace; the others are timed
//!   at it in each review span.
//! - **Pace.** At each parent check a viewer asks of each neighbour's
//!   HAVEs the pace its decisions need (HAVE_PACE; the sender's side is
//!   `scheduler_peer`'s). Prompt from every neighbour while a stream has
//!   no open parent: it grafts by their lags, and a lazy neighbour's read
//!   high and fail the `ahead` test, so a graft among the prompt few would
//!   pass over closer peers. Otherwise prompt from every peer it pushes to
//!   (their frames back carry the acknowledgements of our pushes; the
//!   seed asks this too, and lazy of the rest), from its open and pending
//!   parents, from its contenders (candidates whose announcement lag for a
//!   stream comes under the parent's announcement or push lag plus
//!   [`PACE_MARGIN`]), and from the [`PACE_FALLBACK_K`] best candidates of
//!   each stream within [`PACE_MISS_SPAN`] of a miss (pull repairs by
//!   their announcements); lazy from the rest. A miss on one stream so
//!   leaves most neighbours lazy, and one with no candidate but its
//!   parents makes every neighbour prompt. Since a lazy neighbour's lag
//!   reads high by the lazy hold, it could never win its way back: every
//!   [`PACE_REVIEW`] all go prompt for [`PACE_REVIEW_SPAN`] before the
//!   rule applies again, and a prune or a lost parent makes them prompt at
//!   once and starts a span.
//! - **Prune.** A parent that went silent ([`PRUNE_SILENCE`]) or whose miss
//!   rate is too high ([`PRUNE_MISS_RATE`]) is cancelled (STREAM_CANCEL).
//!   Misses in a row alone prune nothing: one lost frame carries a dozen
//!   pushes.
//! - **Release.** A prune, a shed (STREAM_CLOSE from the parent), an
//!   unsubscribe or a closed channel releases the stream's expected chunks
//!   to pull at once, cancels those due from the parent at it if it is
//!   still a neighbour (its queued pushes outlive the subscription) and
//!   leaves them to the other channels as a miss is, and gives every
//!   channel a write cycle. A switch keeps them expected: the old parent
//!   queued those pushes before our cancel, and the deadlines catch what
//!   doesn't come.
//! - **Bad answers.** A request answered by neither OPEN nor CLOSE within
//!   [`OPEN_TIMEOUT`] is cancelled. An OPEN of a stream we asked the peer
//!   for and aren't waiting on is ignored, and draws one STREAM_CANCEL if
//!   the request stands uncancelled. An OPEN more than a live window past the
//!   request would never be expected to deliver anything, so nothing could
//!   prune it: it counts as a decline. Pushes of a stream from a peer that
//!   isn't its parent trigger another STREAM_CANCEL, at most once per
//!   [`UNSOLICITED_CANCEL_INTERVAL`]. Invalid data from the parent is a
//!   miss, released at once. A peer that declined, shed or timed out is
//!   backed off for [`DECLINE_BACKOFF`], and one with an unacceptable OPEN
//!   for [`PRUNE_BACKOFF`]. A pruned parent is backed off by the child's
//!   own count: [`PRUNE_BACKOFF`] if it never pushed us anything (a liar
//!   that announces first, grafted after every fixed backoff, would cost
//!   each child about a second of every eleven), [`PRUNE_BACKOFF_PUSHED`]
//!   if it did (a parent that fell behind for a moment, as a seed whose
//!   uplink halved, would otherwise lose its child for many times the
//!   moment), each doubling with the prunes in a row, which start over
//!   once its pushes arrived over [`SERVED_SPAN`].
//! - **Parent log.** At the driver's word ([`crate::Runner::set_parent_log`])
//!   each change of a stream's open parent is kept for the driver
//!   ([`ParentChange`]): an open, a switch, our prune or cancel, the
//!   parent's shed, and a parent lost with its channel or to a new stream.
//! - **Reports.** Per parent and stream we tally its hits, its late pushes
//!   and its misses, as the prune rules count them, and the oldest chunk
//!   it missed: a seed counts only the misses of the chunks it pushed the
//!   parent ([`seed`], Served holders). Per stream we also sum the one-way
//!   delays ([`codec::Delays`]: arrival less the time the chunk's unit was
//!   signed, which its signature covers) of our first copies of its chunks
//!   from anyone, outside a backlog; per parent, of its hits, and of the
//!   first copies of the chunks it missed (their repairs), whenever and
//!   from whomever they come. Every
//!   [`REPORT_INTERVAL`] the tallies go out as ANNOUNCE entries, and the
//!   per-stream delays as its stream items, to each neighbour that asked
//!   for them (an ANNOUNCE with neither) within [`REPORT_LEASE`], leaving
//!   out the entries about that neighbour, and start over: a node that
//!   tallies no parent still reports its own delays. A parent is named by
//!   the id its driver gave it. Only an adaptive seed asks ([`seed`]). A
//!   seed times its neighbours by these, not by their HAVEs, so it asks
//!   lazy HAVEs of every neighbour it doesn't push to.
//! - **Push reads.** With PUSH_READs on ([`crate::push_read`]) a child
//!   follows how it reads its parents' pushes and reports the units to a
//!   parent of at least two streams, and a parent takes its children's. No
//!   decision reads a report, but a message that rides no other frame queues
//!   its peer for a write of its own at the tick, whose frame carries the
//!   requests and the held HAVEs a later one would have. So the sends move
//!   the swarm, and what a reader of the reports does is measured against a
//!   swarm with PUSH_READs on and no reader, not one with them off.
//!
//! # Parent side
//!
//! - **Thicket.** A non-seed node is *interior* (forwards to children) for
//!   at most one stream: the first it accepts a subscriber for, until it has
//!   had none for [`INTERIOR_IDLE`]. The seed is interior for every stream.
//! - **Admission.** A STREAM_REQUEST is accepted while the committed push,
//!   plus one more subscriber, stays under [`INTERIOR_UTILIZATION`] of the
//!   measured capacity for the interior stream, or [`EXTRA_UTILIZATION`]
//!   for another. What the node writes past its pushes doesn't count:
//!   answers yield to pushes, and a relay busy answering its neighbours'
//!   pulls would turn away the children that would stop pulling.
//!   A subscriber costs the stream's rate per stream times
//!   [`PUSH_OVERHEAD`], read by the source's clock (the munros' signed
//!   times) over the newest whole munros written over [`STORE_RATE_SPAN`],
//!   so neither a stall nor a burst in how they reach us moves it, and held
//!   across a gap in the stream until a span after it is stored
//!   (`SwarmState::stream_cost`). Before the upload is measured or a span
//!   stored, [`UNMEASURED_FANOUT`] subscribers per interior stream and no
//!   others. A repeat from a subscriber is always
//!   accepted; a declined request is answered with STREAM_CLOSE. A peer that
//!   announced nothing and sent nothing valid for [`SILENT`] is declined, at
//!   a seed too, and its subscriptions close: a free rider that keeps its
//!   uplink to itself pulls what it wants, behind every push.
//! - **Shedding.** While the uplink is busy [`SHED_UTILIZATION`] of the time,
//!   at most once per [`SHED_INTERVAL`], enough subscribers are closed to
//!   bring the committed push under the interior target: extra streams
//!   first, then the newest.
//! - **Margin.** A sim scales the admission and shedding targets and the
//!   seed budget's together ([`UtilizationTargets`]), the shed target at
//!   most what a saturated uplink's busy time reads; a real node keeps them
//!   as they are.
//! - **Pushes** carry the time they were queued. At write time a push that
//!   waited longer than [`PUSH_STALE`] is dropped (the child has released
//!   it), and so is one of a chunk the child has announced or cancelled
//!   since. A STREAM_REQUEST leaves a push still queued to the child its
//!   place and time, so no request extends a push's wait past
//!   [`PUSH_STALE`] (a child that asks again and again would keep a
//!   starved link's backlog alive); one already stale is dropped then, and
//!   its chunk queued afresh, as one not queued. A CANCEL covers a chunk
//!   whatever the child asked for it by: a child that cancelled a request
//!   doesn't want the chunk's push either. An adaptive seed still counts a
//!   cancelled push's wait in its queue.
//! - **The upload** is the runner's measurement, shared by its swarms, and
//!   its capacity the reading of the node's one meter ([`crate::upload_meter`]).
//!
//! # Seed allocation
//!
//! What a seed pushes to whom is its admission's choice: see [`seed`].
//!
//! # Interaction with pull and reciprocity
//!
//! - Pushes add nothing to the request window's flight and give it no
//!   delay or round-trip samples (a push has no request time); the
//!   controller sees them only as delivered bytes. Push load is bounded by
//!   admission, shedding, the child's deadlines and prunes, and stale drops;
//!   pull answers on the same link see push queueing in their delays.
//! - Pushes go before request answers: within a peer's queue, and across
//!   peers through the answer gate ([`crate::answer_gate`]), which writes
//!   no answer while a push waits on a link that drains. Otherwise the
//!   transport's weights decide between peers.
//! - Pushed data counts toward upload weights like pulled data (verified
//!   and new only), so a child weighs its parent highly. Children never send
//!   a parent the stream they get from it.
//!
//! # Bounds
//!
//! - Expected-chunk marking is clipped like the HAVE walk (the new chunks
//!   within the tracked history) and stops at a window of deadlines
//!   ([`max_pending_requests`]); chunks past it are left to pull.
//! - The expected and released chunk maps, and a channel's cancelled
//!   chunks, are bounded by the window and pruned at GC. A release walks
//!   only the expected map, once per event.
//! - The parent log holds at most [`PARENT_LOG_CAP`] changes between the
//!   driver's takes, and counts the rest as lost.
//! - Parent checks, the pace's included, cost O(streams × channels) per
//!   [`PARENT_CHECK_INTERVAL`] (the pace's fallback keeps
//!   [`PACE_FALLBACK_K`] candidates per stream); shedding sorts the subscribers at most once
//!   per [`SHED_INTERVAL`].
//! - Per-stream state is fixed: one subscription and one sum of first
//!   copies' delays per stream; one lag, announce time, backoff, prune
//!   count, cancel time and tally per channel and stream; one subscriber
//!   entry per channel and stream. A report due to a neighbour holds at
//!   most twice the stream count of entries and an item per stream. The
//!   misses awaiting their repairs are bounded by the window and pruned at
//!   GC.
//!
//! # Wire
//!
//! STREAM_REQUEST/OPEN/CANCEL/CLOSE are used with their v2 meanings
//! (CLOSE from a provider: not, or no longer, pushing this stream), so the
//! hybrid mixes with nodes in any mode, ANNOUNCE carries reports to
//! whoever asked for them, and HAVE_PACE the pace the sender asks of the
//! receiver's HAVEs to it. CANCEL of a chunk covers its push as well as its
//! request. The child side assumes nothing more of a parent: one that never
//! declines or sheds, or keeps pushing after STREAM_CANCEL or CANCEL, is
//! contained by deadlines, silence pruning and repeated cancels.
//!
//! This is a child module of `scheduler_peer` so it can reach the
//! scheduler's private state; the hooks there call into it only in
//! `Hybrid`.

use std::collections::{BTreeMap, VecDeque};

use strims_base::stats::Sma;
use strims_base::time::{Duration, Time};
use strims_binmap::{Bin, Cursor, Map};

use super::seed_log::{SeedClose, SeedDecisionKind, SeedRequest, SendFate};
use super::{
    PeerChannelScheduler, PeerSwarmScheduler, REQUEST_BACKOFF, StreamMessage, SwarmState,
    max_pending_requests,
};
use crate::bin_queue::BinQueue;
use crate::channel::MeteredWriter;
use crate::codec::{
    self, Announce, AnnounceEntry, AnnounceStream, Delays, HavePace, MAX_ANNOUNCE_ENTRIES,
    MAX_ANNOUNCE_STREAMS, MESSAGE_TYPE_LEN, Message, MessageWriter, Stream,
};
use crate::options::PushMode;
use crate::push_read::{MIN_STREAMS, PushReadOutcome, PushReads};
use crate::route::ROUTE_MARGIN;
use crate::runner::{PeerKey, SwarmKey};
use crate::scheduler::{PeerPriority, PeerTaskQueue};
use crate::tap::{
    Admission, AdmitRule, LagEstimate, ParentAction, ParentChoice, Prune, Shed, TapKind, Upload,
};
use crate::upload_meter::SATURATED_READING;
#[cfg(doc)]
use crate::upload_meter::SEED_GROWTH;
pub(crate) use crate::upload_meter::UploadInfo;

#[path = "scheduler_seed.rs"]
pub mod seed;

/// How often streams look for a parent, re-evaluate the one they have, and
/// time out unanswered requests.
pub const PARENT_CHECK_INTERVAL: Duration = Duration::from_millis(500);
/// A STREAM_REQUEST answered by neither STREAM_OPEN nor STREAM_CLOSE is
/// cancelled after this (a lost message, or a peer that ignores it).
pub const OPEN_TIMEOUT: Duration = Duration::SECOND;
/// A peer that declined, shed or never answered a stream isn't asked for
/// it again for this long.
pub const DECLINE_BACKOFF: Duration = Duration::from_secs(3);
/// A parent pruned for misses before it pushed us anything isn't asked for
/// the stream again for this long, doubling with each prune in a row (at
/// most [`MAX_PRUNE_DOUBLINGS`] times).
pub const PRUNE_BACKOFF: Duration = Duration::from_secs(10);
/// One that pushed before it fell behind, for this long, doubling likewise:
/// its misses were most likely a passing overload, which a fixed backoff
/// outlasts many times over.
pub const PRUNE_BACKOFF_PUSHED: Duration = Duration::from_secs(2);
/// A parent whose pushes arrived over this long served: its prunes in a row
/// start over.
pub const SERVED_SPAN: Duration = Duration::from_secs(10);
/// A prune backoff doubles at most this many times.
pub const MAX_PRUNE_DOUBLINGS: u32 = 3;
/// Deviations of the parent's push delay a deadline allows ...
pub const DEADLINE_K: f64 = 4.0;
/// ... or this times its recent peak, whichever is longer. Pushes leave in
/// bursts (a munro's chunks to every child), so the delay is a sawtooth
/// whose top a mean and deviation underestimate.
pub const DEADLINE_PEAK_FACTOR: f64 = 1.25;
/// The peak decays toward the mean over this long.
pub const PEAK_DECAY: Duration = Duration::from_secs(4);
/// Added to every deadline (and its minimum).
pub const DEADLINE_MARGIN: Duration = Duration::from_millis(50);
/// The longest deadline: past this, pull is the better bet. A deadline
/// runs from when the chunk was first announced by anyone, so it bounds how
/// far the parent may trail the fastest neighbour.
pub const DEADLINE_MAX: Duration = Duration::SECOND;
/// The deadline before a parent's first push, if nothing is known about the
/// peer; normally a new parent's delay estimate starts from how late it
/// announced the stream before.
pub const DEADLINE_INITIAL: Duration = Duration::from_millis(300);
/// Deadlines are rounded up to this, so a burst of chunks shares a timer.
pub const DEADLINE_GRANULARITY: Duration = Duration::from_millis(10);
/// A chunk past its deadline that no other holder is expected to deliver
/// before the parent's last chance ([`DEADLINE_MAX`]) looks for one again
/// this often.
pub const RELEASE_RECHECK: Duration = Duration::from_millis(100);
/// A peer's announcement lag stays plausible this many mean deviations
/// past its mean ([`crate::route`]).
pub const HORIZON_DEVS: f64 = 2.0;
/// A parent that delivered nothing for this long while at least
/// [`PRUNE_SILENT_MISSES`] chunks missed is pruned (dead, withholding, or
/// cut off).
pub const PRUNE_SILENCE: Duration = Duration::SECOND;
pub const PRUNE_SILENT_MISSES: u32 = 4;
/// The miss rate (an EWMA over expected chunks) that prunes a parent ...
pub const PRUNE_MISS_RATE: f64 = 0.25;
/// ... once it was expected to deliver this many chunks ...
pub const PRUNE_MIN_EXPECTED: u64 = 64;
/// ... and has been the parent this long (a munro is a burst of up to 64
/// misses for one stream).
pub const PRUNE_MIN_AGE: Duration = Duration::from_secs(2);
/// The miss rate EWMA's weight per expected chunk: slow enough that a lost
/// frame (a burst of a dozen misses) stays under the limit.
const MISS_ALPHA: f64 = 1.0 / 64.0;
/// A non-parent must announce a stream this much (or a quarter of the
/// parent's lag, if more) sooner than the parent announces it (it is closer
/// to the source) ...
pub const SWITCH_MARGIN: Duration = Duration::from_millis(50);
/// ... or this much sooner than the parent's pushes arrive (the parent is
/// slow) ...
pub const SLOW_PARENT_MARGIN: Duration = Duration::from_millis(250);
/// ... at this many parent checks in a row before we graft onto it ...
pub const SWITCH_CHECKS: u32 = 3;
/// ... and not within this long of the parent's STREAM_OPEN.
pub const SWITCH_HOLD: Duration = Duration::from_secs(5);
/// A candidate's announcement lag counts only if it announced the stream
/// this recently.
pub const CANDIDATE_FRESHNESS: Duration = Duration::from_secs(2);
/// A viewer asks prompt HAVEs of a neighbour that announces a stream less
/// than this past its parent's announcement or push lag: twice
/// [`SWITCH_MARGIN`], so a neighbour drifting toward the switch test's
/// margin is timed at its true pace before it can beat the parent.
pub const PACE_MARGIN: Duration = Duration::from_millis(2 * SWITCH_MARGIN.as_millis());
/// Every this long a viewer asks prompt HAVEs of every neighbour for
/// [`PACE_REVIEW_SPAN`]: a lazy neighbour's announcement lag reads high by
/// the lazy hold, so it could never show that it came closer to the source
/// than the parent. Short against the parent changes it may miss, long
/// against the span, so neighbours stay lazy most of the time.
pub const PACE_REVIEW: Duration = Duration::from_secs(20);
/// How long a review, a prune or a lost parent keeps every neighbour
/// prompt: [`CANDIDATE_FRESHNESS`], so the lags read in it are the prompt
/// pace's, and long enough for [`SWITCH_CHECKS`] parent checks.
pub const PACE_REVIEW_SPAN: Duration = Duration::from_secs(2);
/// A stream within [`PACE_MISS_SPAN`] of a missed push asks prompt HAVEs of
/// this many of its best candidates (the lowest announcement lags, its
/// parents aside): those its repairs are pulled from, timed at their true
/// pace, while a miss on one stream leaves the other neighbours lazy.
pub const PACE_FALLBACK_K: usize = 3;
/// How long a missed push keeps its stream's best candidates prompt: the
/// repairs of a burst of misses are pulled within it, and a parent that
/// keeps missing is pruned, which makes every neighbour prompt.
pub const PACE_MISS_SPAN: Duration = Duration::SECOND;
/// A provider drops pushes that waited in its queue longer than this: the
/// child has released them to pull long since.
pub const PUSH_STALE: Duration = Duration::SECOND;

/// Whether a push queued at `t` has waited longer than [`PUSH_STALE`] at
/// `now`. Outside hybrid mode pushes carry EPOCH, and never go stale.
pub(crate) fn is_stale(t: Time, now: Time) -> bool {
    t != Time::EPOCH && now - t > PUSH_STALE
}

/// Admission: the projected upload utilization a node accepts a subscriber
/// of its interior stream at (the seed: any stream) ...
pub const INTERIOR_UTILIZATION: f64 = 0.7;
/// ... and a subscriber of another stream at (measured spare upload).
pub const EXTRA_UTILIZATION: f64 = 0.5;
/// Subscribers per interior stream a node accepts before it has measured
/// its upload or stored a span ([`STORE_RATE_SPAN`]).
pub const UNMEASURED_FANOUT: usize = 4;
/// What a subscriber costs relative to the stream's data rate (integrity
/// messages ride along with pushed chunks).
pub const PUSH_OVERHEAD: f64 = 1.25;
/// A subscriber's cost is the stream's rate over the newest whole munros
/// written over at least this long ([`SwarmState::stream_cost`]).
///
/// Whole munros, as a stream is written in them: the seed signs and stores
/// a unit whole, and a parent pushes a munro's chunks together. Each end of
/// a span of whole munros falls at the same place in its munro, so a stream
/// written at a steady cadence reads its rate whatever the bursts' shape.
/// This long, as a stream's own bursts don't cancel so: a
/// video stream's keyframe comes as one, once a GOP, which live encoders
/// keep to 2 s (strims-sim's `CBR_GOP`, the interval streaming services ask
/// of publishers), and over a shorter span every keyframe would read as a
/// rise. It holds seven munros or more, as the writers here sign a unit
/// within 300 ms of its first byte (strims-video's `UnitSigning`;
/// strims-sim's live writes, every 250 ms).
pub const STORE_RATE_SPAN: Duration = Duration::from_secs(2);
/// The busy fraction (time with data queued) at which a provider sheds
/// subscribers ...
pub const SHED_UTILIZATION: f64 = 0.9;
/// ... at most this often.
pub const SHED_INTERVAL: Duration = Duration::SECOND;
/// The most a scaled share of the capacity reaches
/// ([`UtilizationTargets::scaled`]).
pub const MAX_UTILIZATION: f64 = 1.0;

/// The utilization targets admission, shedding and an adaptive seed's budget
/// go by: [`INTERIOR_UTILIZATION`], [`EXTRA_UTILIZATION`],
/// [`SHED_UTILIZATION`] and [`seed::ALLOC_UTILIZATION`], scaled together by
/// one margin ([`crate::Runner::set_utilization_margin`]), 1 at every real
/// node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UtilizationTargets {
    /// Admission's for the interior stream, and what shedding brings the
    /// committed push under.
    pub interior: f64,
    /// Admission's for another stream.
    pub extra: f64,
    /// The busy fraction that sheds, and that halves a seed's window.
    pub shed: f64,
    /// The share of the measured capacity a seed's budget spends.
    pub alloc: f64,
}

impl UtilizationTargets {
    /// Each target times `margin`, capped. Three are shares of the measured
    /// capacity, at most [`MAX_UTILIZATION`]: a commitment past the whole of
    /// it overruns however it is read. The shed target is a busy fraction, at
    /// most [`SATURATED_READING`], what an uplink busy throughout reads at
    /// every phase of its reading: over that, a saturated node would shed at
    /// some phases and never at others. Margin 1 gives the constants
    /// exactly; one that isn't positive and finite counts as 1. Their order,
    /// extra < interior < shed, holds while the margin is under
    /// [`SATURATED_READING`] / [`INTERIOR_UTILIZATION`] (about 1.36), past
    /// which the interior target passes the shed target, which a busy
    /// fraction caps and a share doesn't.
    pub fn scaled(margin: f64) -> UtilizationTargets {
        let margin = if margin.is_finite() && margin > 0.0 {
            margin
        } else {
            1.0
        };
        let share = |target: f64| (target * margin).min(MAX_UTILIZATION);
        UtilizationTargets {
            interior: share(INTERIOR_UTILIZATION),
            extra: share(EXTRA_UTILIZATION),
            shed: (SHED_UTILIZATION * margin).min(SATURATED_READING),
            alloc: share(seed::ALLOC_UTILIZATION),
        }
    }
}

impl Default for UtilizationTargets {
    fn default() -> UtilizationTargets {
        UtilizationTargets::scaled(1.0)
    }
}
/// How long a peer may announce nothing and send nothing valid, from the
/// first chunk we sent it since it last did, before it takes no push from
/// us: a viewer announces what it receives, so one that doesn't gives
/// nothing back. A viewer that has received nothing has nothing to
/// announce, and isn't silent.
pub const SILENT: Duration = Duration::from_secs(5);
/// The requests that time out within [`SILENT`] of the first, with no
/// valid chunk from the peer, that make an announcing peer silent: one
/// that announces what it never sends.
pub const SILENT_UNANSWERED: u32 = 8;
/// A non-seed node whose interior stream has had no subscribers this long
/// lets another stream claim it.
pub const INTERIOR_IDLE: Duration = Duration::from_secs(10);
/// Unsolicited pushes from a peer trigger a STREAM_CANCEL for their stream
/// at most this often.
pub const UNSOLICITED_CANCEL_INTERVAL: Duration = Duration::SECOND;
/// How often a node reports how its parents pushed to it.
pub const REPORT_INTERVAL: Duration = Duration::SECOND;
/// A node reports to a neighbour for this long after the neighbour asked.
pub const REPORT_LEASE: Duration = Duration::from_secs(10);

/// An exponentially weighted delay estimate (TCP's RTO estimator: mean
/// with weight 1/8, mean deviation with weight 1/4), plus a peak that
/// decays linearly toward the mean over [`PEAK_DECAY`]. Only basic float
/// operations, so it is deterministic on every target.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct LagEwma {
    /// Nanoseconds.
    mean: f64,
    dev: f64,
    peak: f64,
    n: u32,
    last: Time,
}

impl LagEwma {
    fn update(&mut self, sample: Duration, now: Time) {
        let x = sample.as_nanos().max(0) as f64;
        if self.n == 0 {
            self.mean = x;
            self.dev = x / 2.0;
            self.peak = x;
        } else {
            let err = x - self.mean;
            self.mean += err / 8.0;
            self.dev += (err.abs() - self.dev) / 4.0;
            let dt = (now - self.last).as_nanos().max(0) as f64;
            let k = (dt / PEAK_DECAY.as_nanos() as f64).min(1.0);
            self.peak -= (self.peak - self.mean).max(0.0) * k;
            self.peak = self.peak.max(x);
        }
        self.n = self.n.saturating_add(1);
        self.last = now;
    }

    fn fresh(&self, now: Time) -> bool {
        self.n > 0 && now - self.last <= CANDIDATE_FRESHNESS
    }

    fn mean(&self) -> Duration {
        Duration::from_nanos(self.mean as i64)
    }

    /// How late a sample still fits the estimate: the decaying peak, or
    /// the mean plus [`HORIZON_DEVS`] deviations, whichever is later.
    fn horizon(&self) -> Duration {
        Duration::from_nanos(self.peak.max(self.mean + HORIZON_DEVS * self.dev) as i64)
    }

    /// How long a push from this parent may take.
    fn deadline(&self) -> Duration {
        if self.n == 0 {
            return DEADLINE_INITIAL;
        }
        let d = (self.mean + DEADLINE_K * self.dev).max(DEADLINE_PEAK_FACTOR * self.peak);
        (Duration::from_nanos(d as i64) + DEADLINE_MARGIN).clamp(DEADLINE_MARGIN, DEADLINE_MAX)
    }

    /// The estimate as the tap reports it.
    fn estimate(&self) -> LagEstimate {
        let d = |x: f64| Duration::from_nanos(x as i64);
        LagEstimate {
            mean: d(self.mean),
            dev: d(self.dev),
            peak: d(self.peak),
            deadline: self.deadline(),
        }
    }
}

/// A peer we asked for a stream, or receive it from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Parent {
    pub(crate) peer: PeerKey,
    start: Bin,
    /// `NIL` until the next tick when set without a clock
    /// (`Runner::request_stream`).
    since: Time,
    /// The peer's announcement lag when we asked: the first estimate of
    /// its push delay.
    hint: LagEwma,
}

/// The child side of one stream.
#[derive(Clone, Debug, Default)]
pub(crate) struct Subscription {
    /// The parent pushing the stream to us.
    pub(crate) open: Option<Parent>,
    /// A STREAM_REQUEST in flight: the first parent, or a faster one to
    /// switch to (graft before prune).
    pending: Option<Parent>,
    /// The open parent's push delay: arrival after the chunk was first
    /// seen anywhere. Starts from its announcement lag.
    lag: LagEwma,
    /// Pushes measured (`lag` starts with announcement samples).
    pushes: u32,
    miss_rate: f64,
    expected: u64,
    /// Misses since the last hit, and when that was (the open, at first).
    silent_misses: u32,
    last_hit: Time,
    switch_votes: u32,
}

impl Subscription {
    fn on_open(&mut self, p: Parent) {
        *self = Subscription {
            open: Some(p),
            last_hit: p.since,
            lag: p.hint,
            ..Default::default()
        };
    }

    fn on_hit(&mut self, now: Time) {
        self.silent_misses = 0;
        self.last_hit = now;
        self.miss_rate *= 1.0 - MISS_ALPHA;
    }

    fn on_miss(&mut self) {
        self.silent_misses = self.silent_misses.saturating_add(1);
        self.miss_rate = self.miss_rate * (1.0 - MISS_ALPHA) + MISS_ALPHA;
    }

    /// Whether the parent is due a prune: the rules that hold, silent and
    /// lossy, if either does.
    fn prune_rule(&self, now: Time) -> Option<(bool, bool)> {
        let open = self.open?;
        let silent = self.silent_misses >= PRUNE_SILENT_MISSES
            && !self.last_hit.is_nil()
            && now - self.last_hit >= PRUNE_SILENCE;
        let lossy = self.expected >= PRUNE_MIN_EXPECTED
            && self.miss_rate > PRUNE_MISS_RATE
            && !open.since.is_nil()
            && now - open.since >= PRUNE_MIN_AGE;
        (silent || lossy).then_some((silent, lossy))
    }

    /// A prune by `rule` of `parent` (already taken from `open`), as the
    /// tap reports it.
    fn prune_why(&self, (silent, lossy): (bool, bool), parent: &Parent, now: Time) -> Prune {
        let since = |t: Time| (!t.is_nil()).then(|| now - t);
        Prune {
            silent,
            lossy,
            silent_misses: self.silent_misses.into(),
            since_hit: since(self.last_hit),
            miss_rate_ppm: (self.miss_rate * 1e6) as u64,
            expected: self.expected,
            pushes: self.pushes.into(),
            age: since(parent.since),
            lag: self.lag.estimate(),
        }
    }
}

/// How a parent pushed one stream to us since the last report tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    hits: u64,
    late: u64,
    misses: u64,
    /// The oldest chunk of the misses.
    oldest_miss: Option<Bin>,
    /// The hits' one-way delays, and the repairs' of its misses.
    hit_delays: Delays,
    repairs: Delays,
}

impl Tally {
    fn is_empty(&self) -> bool {
        *self == Tally::default()
    }

    fn hit(&mut self, delay: Option<i64>) {
        self.hits = self.hits.saturating_add(1);
        if let Some(ms) = delay {
            self.hit_delays.sample(ms);
        }
    }

    /// A miss of chunk `x`.
    fn miss(&mut self, x: Bin) {
        self.misses = self.misses.saturating_add(1);
        self.oldest_miss = Some(self.oldest_miss.map_or(x, |o| o.min(x)));
    }

    fn entry<'a>(&self, stream: Stream, parent: &'a [u8]) -> AnnounceEntry<'a> {
        AnnounceEntry {
            stream,
            hits: self.hits,
            late: self.late,
            misses: self.misses,
            oldest_miss: self.oldest_miss,
            hit_delays: self.hit_delays,
            repairs: self.repairs,
            parent,
        }
    }
}

/// A chunk's one-way delay to us ([`codec::Delays`]): its arrival at `now`
/// less `signed`, when its unit was signed, in whole milliseconds rounded
/// down, so that a clock offset shifts every delay by the same amount.
pub(crate) fn one_way_delay(signed: Time, now: Time) -> i64 {
    (now - signed).as_nanos().div_euclid(1_000_000)
}

/// Encoded ANNOUNCE entries or stream items: the bytes, the end of each,
/// and how many are written.
#[derive(Clone, Debug, Default)]
struct ReportSection {
    bytes: Vec<u8>,
    ends: Vec<usize>,
    sent: usize,
}

impl ReportSection {
    /// Appends one, `len` bytes written by `encode`.
    fn push(&mut self, len: usize, encode: impl FnOnce(&mut [u8]) -> Result<usize, codec::Error>) {
        let start = self.bytes.len();
        self.bytes.resize(start + len, 0);
        match self.bytes.get_mut(start..).map(encode) {
            Some(Ok(_)) => self.ends.push(self.bytes.len()),
            _ => self.bytes.truncate(start),
        }
    }

    fn end(&self, i: usize) -> usize {
        i.checked_sub(1)
            .and_then(|i| self.ends.get(i))
            .copied()
            .unwrap_or(0)
    }

    /// The unsent ones that fit in `room` bytes, at most `max`: how many,
    /// and the range of their bytes.
    fn fit(&self, room: usize, max: usize) -> (usize, core::ops::Range<usize>) {
        let start = self.end(self.sent);
        let mut end = self.sent;
        while end < self.ends.len() && end - self.sent < max && self.end(end + 1) - start <= room {
            end += 1;
        }
        (end - self.sent, start..self.end(end))
    }

    fn left(&self) -> bool {
        self.sent < self.ends.len()
    }
}

/// A report to one neighbour that asked: its entries and stream items.
#[derive(Clone, Debug, Default)]
pub(crate) struct Report {
    /// Bound: `2 × stream_count` entries.
    entries: ReportSection,
    /// Bound: one per stream.
    streams: ReportSection,
}

/// Per channel, per stream: what we know about the peer as a parent.
#[derive(Clone, Debug)]
pub(crate) struct PushChannel {
    /// How long after a chunk was first seen the peer announces it.
    /// Bound: one per stream.
    have_lag: Vec<LagEwma>,
    /// At a seed, when the peer last announced a chunk of the stream we
    /// published. Bound: one per stream.
    announced: Vec<Time>,
    /// The newest chunk of each stream the peer announced before we held
    /// it. Bound: one per stream.
    ahead: Vec<Option<Bin>>,
    /// Not a candidate for the stream until then. Bound: one per stream.
    backoff: Vec<Time>,
    /// The peer's prunes in a row as the stream's parent. Bound: one per
    /// stream.
    prunes: Vec<u32>,
    /// When we last cancelled the peer's unsolicited pushes of the stream.
    /// Bound: one per stream.
    cancel_at: Vec<Time>,
    /// Chunks the peer cancelled: their pushes are dropped at write time.
    /// Bound: the window ([`PeerSwarmScheduler::push_cancelled`] admits
    /// only bins within a live window of our newest, pruned at GC).
    cancelled: Map,
    /// How the peer pushed each stream to us since the last report tick.
    /// Bound: one per stream.
    tally: Vec<Tally>,
    /// When the peer last asked for our reports (`NIL`: never), and the
    /// report it is due.
    asked: Time,
    report: Report,
    /// An adaptive seed's record of the peer.
    holder: seed::Holder,
    /// Where an adaptive seed's pushes to the peer started in its tenure.
    tenure: seed::Tenure,
    /// An adaptive seed's tallies of the peer's reports.
    heard: seed::Heard,
    /// With PUSH_READs on, how we read the peer's pushes and what we pushed
    /// it and took of its PUSH_READs; `None` until either happens.
    reads: Option<Box<PushReads>>,
}

impl PushChannel {
    /// Whether the peer asked for our reports within [`REPORT_LEASE`]: only
    /// a seed asks.
    pub(crate) fn asks_reports(&self, now: Time) -> bool {
        !self.asked.is_nil() && now - self.asked <= REPORT_LEASE
    }

    pub(crate) fn new(streams: usize) -> PushChannel {
        PushChannel {
            have_lag: vec![LagEwma::default(); streams],
            announced: vec![Time::NIL; streams],
            ahead: vec![None; streams],
            backoff: vec![Time::EPOCH; streams],
            prunes: vec![0; streams],
            cancel_at: vec![Time::EPOCH; streams],
            cancelled: Map::new(),
            tally: vec![Tally::default(); streams],
            asked: Time::NIL,
            report: Report::default(),
            holder: seed::Holder::default(),
            tenure: seed::Tenure::default(),
            heard: seed::Heard::default(),
            reads: None,
        }
    }

    /// The channel's PUSH_READ state, made on first use.
    pub(crate) fn reads(&mut self) -> &mut PushReads {
        self.reads.get_or_insert_default()
    }

    /// Drops the PUSH_READ state.
    pub(crate) fn forget_reads(&mut self) {
        self.reads = None;
    }

    /// The channel's PUSH_READ state, if it was made.
    pub(crate) fn reads_made(&mut self) -> Option<&mut PushReads> {
        self.reads.as_deref_mut()
    }

    fn tally(&mut self, stream: Stream) -> Option<&mut Tally> {
        self.tally.get_mut(usize::from(stream))
    }

    /// Whether the peer announced a chunk of `stream` we published within
    /// [`CANDIDATE_FRESHNESS`] (at a seed).
    pub(crate) fn announces(&self, stream: Stream, now: Time) -> bool {
        self.announced
            .get(usize::from(stream))
            .is_some_and(|&t| !t.is_nil() && now - t <= CANDIDATE_FRESHNESS)
    }

    /// Whether the peer announced, before we held it, a chunk of stream
    /// `i` at least as new as `head`, the newest we hold.
    fn ahead_of(&self, i: usize, head: Option<Bin>) -> bool {
        self.ahead
            .get(i)
            .copied()
            .flatten()
            .is_some_and(|a| head.is_none_or(|h| a >= h))
    }

    /// The peer's announcement-lag estimate for `stream`, as the forecast
    /// log records it; `None` before its first sample.
    pub(crate) fn lag_estimate(&self, stream: usize, now: Time) -> Option<super::LagSnapshot> {
        let l = self.have_lag.get(stream).filter(|l| l.n > 0)?;
        Some(super::LagSnapshot {
            mean: l.mean(),
            horizon: l.horizon(),
            samples: l.n,
            fresh: l.fresh(now),
        })
    }

    /// Appends to `lags` the peer's announcement lag per stream, where
    /// fresh: its mean, and how late it still fits.
    pub(crate) fn fresh_lags(&self, now: Time, lags: &mut Vec<Option<(Duration, Duration)>>) {
        lags.extend(
            self.have_lag
                .iter()
                .map(|l| l.fresh(now).then(|| (l.mean(), l.horizon()))),
        );
    }

    fn back_off(&mut self, stream: Stream, until: Time) {
        if let Some(b) = self.backoff.get_mut(usize::from(stream)) {
            *b = (*b).max(until);
        }
    }

    /// The backoff for a prune of the peer as the stream's parent, by what
    /// it pushed us between `since` (when it opened) and `last_hit`.
    fn prune_backoff(&mut self, stream: Stream, since: Time, last_hit: Time) -> Duration {
        let pushed = !since.is_nil() && last_hit > since;
        let Some(n) = self.prunes.get_mut(usize::from(stream)) else {
            return PRUNE_BACKOFF;
        };
        if pushed && last_hit - since >= SERVED_SPAN {
            *n = 0;
        }
        let base = if pushed {
            PRUNE_BACKOFF_PUSHED
        } else {
            PRUNE_BACKOFF
        };
        let backoff = base * (1 << (*n).min(MAX_PRUNE_DOUBLINGS));
        *n = n.saturating_add(1);
        backoff
    }
}

/// Counters; see [`PushStats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PushCounters {
    expected: u64,
    hits: u64,
    misses: u64,
    late: u64,
    unsolicited: u64,
    requests_sent: u64,
    opens: u64,
    declined: u64,
    open_timeouts: u64,
    shed: u64,
    pruned: u64,
    switched: u64,
    accepted: u64,
    rejected: u64,
    sheds_sent: u64,
    stale_drops: u64,
    suppressed: u64,
}

/// A chunk of a DATA that may have been pushed
/// ([`PeerSwarmScheduler::maybe_pushed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PushedChunk {
    pub(crate) unit: u32,
    pub(crate) stream: Stream,
    pub(crate) bytes: u32,
    pub(crate) requested: bool,
    pub(crate) parent: bool,
}

/// The swarm side of the hybrid: subscriptions, push deadlines, and the
/// provider's interior stream and load.
#[derive(Debug)]
pub(crate) struct PushState {
    /// Bound: one per stream.
    pub(crate) subs: Vec<Subscription>,
    /// Streams with an open parent (skips the marking walk without any).
    open: usize,
    /// Deadlines of push-expected chunks. Bound: [`max_pending_requests`]
    /// (one live window); chunks past it are left to pull.
    deadlines: BinQueue,
    /// The deadlines the chunks in `deadlines` were marked with, of those
    /// a recheck kept expected past them ([`RELEASE_RECHECK`]), for the
    /// tap's [`TapKind::PushMiss`]: set only while the tap is on, and taken
    /// as `deadlines` pops each. Bound: `deadlines`'.
    held_past: BTreeMap<Bin, Time>,
    /// Chunks expected from a parent. Bound: the window (pruned at GC,
    /// cleared on arrival).
    marked: Map,
    /// Chunks released to pull after a miss, to tell late pushes from
    /// hits. Bound: pruned behind the window at GC.
    released: Map,
    /// The misses counted against a parent whose first copies haven't
    /// come: by chunk, the parent. Bound: the window (pruned at GC).
    missed: BTreeMap<Bin, PeerKey>,
    /// Per stream, the one-way delays of our first copies since the last
    /// report tick. Bound: one per stream.
    first: Vec<Delays>,
    /// The one stream a non-seed node forwards.
    interior: Option<Stream>,
    interior_idle_since: Time,
    next_check: Time,
    next_shed: Time,
    next_report: Time,
    /// Chunks stored per second over the last 2 s, for a stream's recent
    /// rate ([`SwarmState::stream_rate`]).
    chunk_rate: Sma,
    /// When the first chunk was stored, and the chunks stored since.
    first_stored: Time,
    stored: u64,
    /// The newest signed time of the chunks stored ([`Time::NIL`] before
    /// any).
    signed: Time,
    /// A whole munro's worth of the chunks stored since the first, each
    /// once stored, oldest first ([`SwarmState::stream_cost`]). Bound: the
    /// munros of the live window.
    munros: VecDeque<StoredMunro>,
    /// Whether the munros' written times are on our clock: from
    /// [`STORE_RATE_SPAN`] after the first chunk stored.
    settled: bool,
    /// What a subscriber costs ([`SwarmState::stream_cost`]).
    cost: Option<f64>,
    pub(crate) upload: UploadInfo,
    stats: PushCounters,
    /// A seed's fixed peers per stream (`Runner::pin_seed_allocation`).
    /// Bound: the caller's lists, one per stream.
    pin: Option<Vec<Vec<PeerKey>>>,
    /// An adaptive seed's allocation, from its first request or check.
    alloc: Option<seed::Allocator>,
    /// The upload measurement the tap last reported; set only while the
    /// tap is on.
    tapped_upload: Option<Upload>,
    /// When the next pace review starts ([`PACE_REVIEW`]): `NIL` before
    /// the first parent check; one at the next check once it passed.
    pace_review: Time,
    /// Until then every neighbour is asked for prompt HAVEs: a review, a
    /// prune or a lost parent.
    pace_prompt_until: Time,
    /// Per stream, until when a miss keeps its best candidates prompt
    /// ([`PACE_MISS_SPAN`]). Bound: one per stream.
    pace_missed: Vec<Time>,
}

impl PushState {
    /// `report_at` is the first report tick.
    pub(crate) fn new(streams: usize, now: Time, report_at: Time) -> PushState {
        PushState {
            subs: vec![Subscription::default(); streams],
            open: 0,
            deadlines: BinQueue::default(),
            held_past: BTreeMap::new(),
            marked: Map::new(),
            released: Map::new(),
            missed: BTreeMap::new(),
            first: vec![Delays::default(); streams],
            interior: None,
            interior_idle_since: Time::NIL,
            next_check: now,
            next_shed: now,
            next_report: report_at,
            chunk_rate: Sma::new(10, Duration::from_millis(200), now),
            first_stored: Time::NIL,
            stored: 0,
            signed: Time::NIL,
            munros: VecDeque::new(),
            settled: false,
            cost: None,
            upload: UploadInfo::default(),
            stats: PushCounters::default(),
            pin: None,
            alloc: None,
            tapped_upload: None,
            pace_review: Time::NIL,
            pace_prompt_until: Time::NIL,
            pace_missed: vec![Time::NIL; streams],
        }
    }

    fn sub(&mut self, stream: Stream) -> Option<&mut Subscription> {
        self.subs.get_mut(usize::from(stream))
    }

    /// A whole munro's worth more stored at `now`, of the live window's
    /// `held` munros, each costing a subscriber `bytes`: its written time,
    /// the span ending at it, and the cost ([`SwarmState::stream_cost`]).
    /// O(the munros of a span).
    fn store_munro(&mut self, now: Time, held: usize, bytes: f64) {
        if !self.settled && now - self.first_stored >= STORE_RATE_SPAN {
            // Onto our clock: the munro stored soonest after it was signed
            // counts as written when stored, the rest as long before as they
            // were signed before it.
            let shift = self.munros.iter().map(|m| m.stored - m.written).min();
            for m in &mut self.munros {
                m.written += shift.unwrap_or(Duration::ZERO);
            }
            self.settled = true;
        }
        let written = match (self.munros.front(), self.munros.back()) {
            (Some(first), Some(prev)) if self.settled => {
                let floor = prev.written.max(now - (prev.written - first.written));
                (prev.written + (self.signed - prev.signed))
                    .max(floor)
                    .min(now)
            }
            _ if self.settled => now,
            _ => self.signed,
        };
        if self.munros.len() >= held {
            self.munros.pop_front();
        }
        self.munros.push_back(StoredMunro {
            stored: now,
            written,
            signed: self.signed,
            cost: None,
        });
        // The span ending at it: back to the newest munro written
        // STORE_RATE_SPAN before it, or the oldest of a full window.
        let n = self.munros.len();
        let start = self
            .munros
            .iter()
            .rev()
            .skip(1)
            .position(|m| written - m.written >= STORE_RATE_SPAN)
            .map(|i| n - 2 - i)
            .or((n >= held).then_some(0));
        let Some(start) = start else {
            return;
        };
        let (Some(first), Some(last)) = (self.munros.get(start), self.munros.back()) else {
            return;
        };
        let took = (last.written - first.written).max(last.stored - first.stored);
        let cost =
            (took > Duration::ZERO).then(|| (n - 1 - start) as f64 * bytes / took.as_secs_f64());
        let before = first.cost;
        if let Some(m) = self.munros.back_mut() {
            m.cost = cost;
        }
        // A span across a gap reads low: the one ending where it starts
        // holds the cost, until a span after the gap is stored.
        self.cost = match (cost, before) {
            (Some(c), Some(b)) => Some(c.max(b)),
            (Some(c), None) => Some(c),
            // No span to read, its munros stored and written at once: the
            // cost holds.
            (None, _) => self.cost,
        };
    }
}

/// A whole munro's worth of chunks stored ([`SwarmState::stream_cost`]).
#[derive(Clone, Copy, Debug)]
struct StoredMunro {
    /// When we stored it.
    stored: Time,
    /// When it counts as written: over the first [`STORE_RATE_SPAN`] we
    /// store, the newest signed time stored; from then on, on our clock, as
    /// long after the munro before as the source signed them apart, but
    /// never after we stored it, nor longer before than the munros we hold
    /// span. So a stream stored as it is written counts as written when
    /// stored, and munros stored late are spread back over the time they
    /// were written.
    written: Time,
    /// The newest signed time stored by then.
    signed: Time,
    /// What a subscriber costs over the span ending at it, when one is.
    cost: Option<f64>,
}

/// Push/pull state of a swarm, for diagnostics and tests. Counters are
/// cumulative.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PushStats {
    pub mode: PushMode,
    /// The open parent per stream.
    pub parents: Vec<Option<PeerKey>>,
    /// Per stream, the open parent's mean push delay (after the chunk was
    /// first seen) and the deadline it gets.
    pub parent_lag: Vec<Option<(Duration, Duration)>>,
    /// The upload measurement admission control last saw: bytes per
    /// second, and the busy fraction in thousandths.
    pub upload_rate: u64,
    pub upload_busy_permille: u32,
    /// The upload capacity the node's meter reads, in bytes per second (0
    /// without a reading), as admission control and shedding take it
    /// (`UploadInfo::relay_capacity`): of the busy time's meter the relay's
    /// reading, bounded by what the node wrote lately, a seed's too, whose
    /// budget takes a reading of its own
    /// ([`seed_budget_capacity`](Self::seed_budget_capacity)); of the uplink
    /// meter or the carried meter, where the node has one
    /// ([`crate::upload_meter`], "Which meter a node has"), the one reading
    /// everything takes.
    pub upload_capacity: u64,
    /// The node's queueing delay past the runner, from its peers' ping
    /// round trips; `None` with too few peers.
    pub upload_queue_delay: Option<Duration>,
    /// The stream a non-seed node forwards.
    pub interior: Option<Stream>,
    /// Subscriptions we serve, all streams.
    pub children: usize,
    /// Chunks marked as expected from a parent.
    pub expected: u64,
    /// Pushes from a parent that arrived before their deadline (or before
    /// anyone announced them).
    pub hits: u64,
    /// Deadlines that passed without the chunk: released to pull.
    pub misses: u64,
    /// Pushes that arrived after their chunk was released.
    pub late: u64,
    /// Data nobody asked for from a peer that isn't our parent for it.
    pub unsolicited: u64,
    /// STREAM_REQUESTs sent.
    pub requests_sent: u64,
    /// Subscriptions opened (STREAM_OPEN accepted).
    pub opens: u64,
    /// STREAM_REQUESTs declined (STREAM_CLOSE while pending).
    pub declined: u64,
    /// STREAM_REQUESTs answered by nothing in [`OPEN_TIMEOUT`].
    pub open_timeouts: u64,
    /// Open subscriptions the parent closed.
    pub shed: u64,
    /// Parents cancelled for misses.
    pub pruned: u64,
    /// Parents replaced by a faster peer.
    pub switched: u64,
    /// STREAM_REQUESTs we accepted as a provider.
    pub accepted: u64,
    /// STREAM_REQUESTs we declined (STREAM_CLOSE).
    pub rejected: u64,
    /// Subscribers we closed because our uplink saturated.
    pub sheds_sent: u64,
    /// Pushes dropped after waiting longer than [`PUSH_STALE`].
    pub stale_drops: u64,
    /// Pushes not sent because the child had announced the chunk (it got
    /// it elsewhere, e.g. pulled it after a miss) or cancelled it.
    pub suppressed: u64,
    /// An adaptive seed's latest check (zero otherwise): the budget in
    /// stream slots (zero until measured), the window and the copies in
    /// effect; and its first wave, the most copies the window opened
    /// before the budget was measured, with the capacity reading (bytes per
    /// second) that sized them: the node's meter's
    /// (`UploadInfo::capacity` over `UploadInfo::for_budget`).
    pub seed_budget: usize,
    pub seed_window: usize,
    pub seed_copies: usize,
    pub seed_first_wave: usize,
    pub seed_first_wave_capacity: u64,
    /// The capacity reading (bytes per second) the latest check measured
    /// `seed_budget` from (`UploadInfo::seed_capacity` over
    /// `UploadInfo::for_budget`): of the busy time's meter the budget's busy
    /// time's, bounded by what the seed wrote lately and, once its window was
    /// cut, by [`SEED_GROWTH`]; of the uplink meter or the carried meter its
    /// reading, as at that check [`upload_capacity`](Self::upload_capacity)
    /// was. Zero until measured.
    pub seed_budget_capacity: u64,
    /// The latest floor (ms) the latest check read
    /// `seed_budget_capacity`'s growth from: the least latest excess of the
    /// seed's links over the last second (`UploadInfo::latest_floor`),
    /// which sets the growth over what it wrote lately ([`SEED_GROWTH`]
    /// while it reads no queue forming, less as one forms). `None` until
    /// measured, where the check read no fresh round trips, and of the uplink
    /// meter or the carried meter, whose growth nothing bounds.
    pub seed_latest_floor_ms: Option<u64>,
    /// Channels, and those whose peer we ask for lazy HAVEs and those whose
    /// peer asked lazy HAVEs of us.
    pub pace_channels: usize,
    pub have_lazy_out: usize,
    pub have_lazy_in: usize,
}

/// Changes a swarm's parent log holds between the driver's takes
/// ([`crate::Runner::take_parent_changes`]); later ones are counted as
/// lost.
pub const PARENT_LOG_CAP: usize = 1 << 12;

/// A change of a stream's open parent, as the parent log records it
/// ([`crate::Runner::set_parent_log`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParentChange {
    pub swarm: SwarmKey,
    pub stream: Stream,
    /// The stream's open parent from now on; `None` for none.
    pub parent: Option<PeerKey>,
    pub why: ParentWhy,
}

/// Why a stream's open parent changed ([`ParentChange`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParentWhy {
    /// A STREAM_OPEN gave a stream without a parent one.
    Open,
    /// A STREAM_OPEN replaced the open parent (graft before prune).
    Switch,
    /// The channel to the parent closed, or a new stream started (a
    /// reset): no one ended the subscription.
    Lost,
    /// We cancelled the parent: for its misses, for an OPEN past our
    /// window, or at the driver's word (`Runner::cancel_stream`).
    Prune,
    /// The parent closed the subscription (STREAM_CLOSE).
    Shed,
}

impl ParentWhy {
    /// Every reason, in [`ParentWhy::name`]'s order: the order of the sims'
    /// vocabulary's reasons (`strims_wan::vocab::REASONS`).
    pub const ALL: [ParentWhy; 5] = [
        ParentWhy::Open,
        ParentWhy::Switch,
        ParentWhy::Lost,
        ParentWhy::Prune,
        ParentWhy::Shed,
    ];

    /// Its name for a table: `open`, `switch`, `lost`, `prune` or `shed`.
    pub fn name(self) -> &'static str {
        match self {
            ParentWhy::Open => "open",
            ParentWhy::Switch => "switch",
            ParentWhy::Lost => "lost",
            ParentWhy::Prune => "prune",
            ParentWhy::Shed => "shed",
        }
    }
}

/// A parent log: the changes since the driver last took them. Bound:
/// [`PARENT_LOG_CAP`], past which they're counted in `lost`.
#[derive(Debug, Default)]
pub(crate) struct ParentLog {
    changes: Vec<ParentChange>,
    lost: u64,
}

impl ParentLog {
    fn push(&mut self, c: ParentChange) {
        if self.changes.len() < PARENT_LOG_CAP {
            self.changes.push(c);
        } else {
            self.lost = self.lost.saturating_add(1);
        }
    }

    /// Moves `o`'s changes in behind its own.
    pub(crate) fn absorb(&mut self, o: ParentLog) {
        self.lost = self.lost.saturating_add(o.lost);
        for c in o.changes {
            self.push(c);
        }
    }

    /// Moves its changes, and how many the cap left out, onto `out`'s.
    pub(crate) fn take_into(&mut self, out: &mut (Vec<ParentChange>, u64)) {
        out.0.append(&mut self.changes);
        out.1 = out.1.saturating_add(std::mem::take(&mut self.lost));
    }
}

/// Records `stream`'s new open parent in `log`, if it's on.
fn note_parent(
    log: &mut Option<ParentLog>,
    swarm: SwarmKey,
    stream: Stream,
    parent: Option<PeerKey>,
    why: ParentWhy,
) {
    if let Some(l) = log.as_mut() {
        l.push(ParentChange {
            swarm,
            stream,
            parent,
            why,
        });
    }
}

/// The fresh announcement lag of `c`'s peer for stream `i` if it is a
/// candidate for the stream: it has a handshake, doesn't choke us, isn't
/// backed off for the stream, announced it within [`CANDIDATE_FRESHNESS`],
/// and announced a chunk at least as new as `head`, the newest we hold,
/// before we held it. Our own subscribers aside (the caller's).
fn candidate_lag(
    c: &PeerChannelScheduler,
    i: usize,
    head: Option<Bin>,
    now: Time,
) -> Option<Duration> {
    if !c.handshake_received || c.choked {
        return None;
    }
    let pc = c.push.as_ref()?;
    if pc.backoff.get(i).is_some_and(|&t| t > now) {
        return None;
    }
    let lag = pc.have_lag.get(i).filter(|l| l.fresh(now))?;
    pc.ahead_of(i, head).then(|| lag.mean())
}

/// The peers we push any of `streams` to, sorted. Bound: the subscribers.
fn pushed_to(streams: &[super::PeerSchedulerStream]) -> Vec<PeerKey> {
    let mut v: Vec<PeerKey> = streams
        .iter()
        .flat_map(|st| st.subscribers.iter().map(|sub| sub.channel))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// The first bin of `stream` after chunk `b`'s.
fn next_stream_bin(b: Bin, stream: Stream, stream_count: u16) -> Bin {
    let n = u64::from(stream_count.max(1));
    let i0 = b.0 / 2 + 1;
    let i = i0 + (u64::from(stream) + n - i0 % n) % n;
    Bin(i.saturating_mul(2))
}

impl SwarmState {
    fn hybrid(&self) -> bool {
        self.push.is_some()
    }

    /// Marks the chunks of subscribed streams in `from..=to` (base bins)
    /// that we neither have nor requested as expected by push, with the
    /// parent's deadline. Called when someone announces past the newest
    /// announced chunk.
    pub(crate) fn mark_push_expected(&mut self, from: Bin, to: Bin, now: Time) {
        let cap = max_pending_requests(self.window);
        let stream_bits = self.stream_bits;
        let Some(p) = self.push.as_mut() else {
            return;
        };
        if p.open == 0 {
            return;
        }
        let mut x = from.0 & !1;
        while x <= to.0 {
            let b = Bin(x);
            x += 2;
            if p.deadlines.len() >= cap {
                return;
            }
            let stream = ((b.0 >> 1) & stream_bits) as usize;
            let Some(sub) = p.subs.get_mut(stream) else {
                continue;
            };
            let Some(open) = sub.open else {
                continue;
            };
            if b < open.start || self.have_bins.filled_at(b) || self.request_bins.filled_at(b) {
                continue;
            }
            self.request_bins.set(b);
            p.marked.set(b);
            if self.held_log.is_some() {
                self.held_marks
                    .entry(b)
                    .or_default()
                    .expected
                    .get_or_insert(now);
            }
            let at = (now + sub.lag.deadline() + DEADLINE_GRANULARITY - Duration::NANOSECOND)
                .truncate(DEADLINE_GRANULARITY);
            p.deadlines.push(b, at);
            sub.expected = sub.expected.saturating_add(1);
            p.stats.expected = p.stats.expected.saturating_add(1);
        }
    }

    /// Chunks were stored, `new_chunks` of them new, the first and the last
    /// of `b` signed at `signed` (`None` without integrity, when our store
    /// time stands in).
    pub(crate) fn push_consumed(
        &mut self,
        b: Bin,
        new_chunks: u64,
        signed: Option<(Time, Time)>,
        now: Time,
    ) {
        let layer = self.signature_layer;
        let held = self.munros_held();
        let bytes = (1u64 << layer) as f64 * self.chunk_size as f64 * PUSH_OVERHEAD
            / f64::from(self.stream_count.max(1));
        let Some(p) = self.push.as_mut() else {
            return;
        };
        p.marked.reset(b);
        if new_chunks == 0 {
            return;
        }
        p.chunk_rate.add(new_chunks, now);
        if p.first_stored.is_nil() {
            p.first_stored = now;
        }
        let (first, last) = signed.unwrap_or((now, now));
        let whole = p.stored >> layer;
        p.stored = p.stored.saturating_add(new_chunks);
        let munros = ((p.stored >> layer) - whole).min(held as u64) as i64;
        for i in 0..munros {
            // A bin's munros, stored at once, signed evenly between its first
            // chunk's time and its last's.
            let at = match munros {
                1 => last,
                _ => first + (last - first) / (munros - 1) * i,
            };
            p.signed = p.signed.max(at);
            p.store_munro(now, held, bytes);
        }
        p.signed = p.signed.max(last);
    }

    /// The munros of the live window, at least two.
    fn munros_held(&self) -> usize {
        usize::try_from(self.window >> self.signature_layer)
            .unwrap_or(usize::MAX)
            .max(2)
    }

    /// Releases the chunks of `stream` still expected from its parent to
    /// pull; the parent in `cancel` gives up those from its start on at
    /// that time. O(expected chunks), at most a window.
    fn release_marked(
        &mut self,
        stream: Stream,
        at: Option<Time>,
        mut cancel: Option<(Bin, &mut PeerChannelScheduler, Time)>,
    ) -> u64 {
        let Some(p) = self.push.as_mut() else {
            return 0;
        };
        let mut n = 0;
        let mut cur = Cursor::filled_at(p.marked.root_bin());
        let mut next = cur.next_base(&p.marked);
        while let Some(x) = next {
            if ((x.0 >> 1) & self.stream_bits) as Stream == stream {
                p.marked.reset(x);
                if self.have_bins.empty_at(x) {
                    self.request_bins.reset(x);
                    n += 1;
                    if let Some(t) = at.filter(|_| self.held_log.is_some()) {
                        self.held_marks
                            .entry(x)
                            .or_default()
                            .released
                            .get_or_insert(t);
                    }
                    if let Some((start, c, now)) = cancel.as_mut()
                        && x >= *start
                    {
                        c.give_up_push(x, *now);
                    }
                }
            }
            next = cur.next_base(&p.marked);
        }
        n
    }

    /// Our store rate per stream times [`PUSH_OVERHEAD`], in bytes per
    /// second, over the last 2 s of wall time: 0 over a stall. Its window
    /// holds the chunks of the last 1.8 to 2 s, divided by 2 s.
    ///
    /// A subscriber's cost is [`Self::stream_cost`]'s rate. This one is what
    /// was stored lately, which the adaptive seed's budget and spill read. A
    /// seed's store rate is its source's, so a 0 is a source that wrote
    /// nothing: the budget holds while it lasts (its `rate > 0` guards),
    /// where a rate held through the stall would have it pay for copies
    /// against an idle uplink's readings. Spill weighs what a holder's link
    /// delivered since the last check against what was written over about as
    /// long. The meters take it as it is (`SwarmFacts::stream_rate`).
    pub(crate) fn stream_rate(&mut self, now: Time) -> f64 {
        let streams = f64::from(self.stream_count.max(1));
        let Some(p) = self.push.as_mut() else {
            return 0.0;
        };
        p.chunk_rate.rate(Duration::SECOND, now) as f64 * self.chunk_size as f64 * PUSH_OVERHEAD
            / streams
    }

    /// What one subscriber of a stream costs in bytes per second, as
    /// admission, shedding and the committed push take it: the stream's
    /// rate per stream times [`PUSH_OVERHEAD`], as a subscriber is pushed
    /// every chunk of its stream we store. `None` until a span is stored.
    ///
    /// A span is the newest whole munros written over [`STORE_RATE_SPAN`]
    /// (every munro the live window holds, where they were written over
    /// less), and its rate their chunks after the first over the time from
    /// its writing to the last's. A stream's rate is its source's, so it is
    /// read by the source's clock, the munros' signed times
    /// (`StoredMunro::written`), and not by when they reach us: a parent's
    /// stall caught up in a burst, or a joining relay's first munros taken
    /// at once, move only our store times. A munro's worth of chunks counts
    /// as written at the newest signed time stored, so munros stored out of
    /// order move a span by a munro at most; a bin's munros stored at once
    /// count as signed evenly between its first chunk's time and its
    /// last's. Each munro's span is read as it is stored, and the cost is
    /// the higher of the newest span's and the one ending where it starts:
    /// a span across a gap in the stream, its source stalled or munros we
    /// skipped behind the window, reads low, and the span before it holds
    /// the cost until a span after the gap is stored. So a rise moves the
    /// cost within a span, and a fall within two. A span written and stored
    /// at one instant reads nothing, and the cost holds.
    ///
    /// A parent can't change a signed time. A source's are taken as they
    /// are over the first [`STORE_RATE_SPAN`] we store, as a joining relay's
    /// burst must be read by them: there a hostile source can read the cost
    /// as low as it likes, and the node admit more of its subscribers than
    /// it can push to, shedding them once the cost is read on our clock, two
    /// spans after its first chunk. From then on its times are held to our
    /// clock: a munro never counts as written after we stored it, nor longer
    /// before than the munros we hold span, and a span takes the longer of
    /// its written and its stored time. So a source's times never raise the
    /// cost past our store rate, and lower it only by spending the lateness
    /// banked under them, munros counted as written before we stored them:
    /// at most the held munros' span, banked no faster than our clock runs.
    /// A parent's delays lower only the spans across them, which the span
    /// before holds.
    ///
    /// The rate the swarm announces is known before anything is stored, but
    /// from its peers' HAVEs, of which one of a far chunk would set it, and
    /// every subscriber's cost with it. Until a span is stored, 2 s of the
    /// stream, which a joining relay may take in its first burst, admission
    /// takes the unmeasured rule.
    pub(crate) fn stream_cost(&self) -> Option<f64> {
        self.push.as_ref()?.cost
    }

    /// [`SwarmState::stream_rate`] from every chunk stored since the
    /// first, over the time since it: high while the first munros arrive.
    pub(crate) fn early_stream_rate(&self, now: Time) -> Option<f64> {
        let p = self.push.as_ref()?;
        let secs = (now - p.first_stored).as_secs_f64();
        (!p.first_stored.is_nil() && secs > 0.0).then(|| {
            p.stored as f64 * self.chunk_size as f64 * PUSH_OVERHEAD
                / f64::from(self.stream_count.max(1))
                / secs
        })
    }

    fn children(&self) -> usize {
        self.streams.iter().map(|st| st.subscribers.len()).sum()
    }
}

impl PeerChannelScheduler {
    /// Writes the report due to the peer, as many ANNOUNCEs as it takes,
    /// each with the stream items that fit, then the entries. An entry is
    /// at most 116 bytes and an item 23, so one always fits an empty frame.
    pub(super) fn write_report(&mut self, cw: &mut MeteredWriter<'_>) -> Result<(), codec::Error> {
        let Some(r) = self.push.as_mut().map(|pc| &mut pc.report) else {
            return Ok(());
        };
        while r.streams.left() || r.entries.left() {
            let room = cw.available().saturating_sub(MESSAGE_TYPE_LEN + 2);
            let (k, items) = r.streams.fit(room, MAX_ANNOUNCE_STREAMS);
            let (n, entries) = r.entries.fit(room - items.len(), MAX_ANNOUNCE_ENTRIES);
            if k == 0 && n == 0 {
                return Err(codec::Error::NotEnoughSpace);
            }
            let a = match (r.entries.bytes.get(entries), r.streams.bytes.get(items)) {
                (Some(e), Some(i)) => Announce::from_bytes(n, e, k, i),
                _ => None,
            };
            let Some(a) = a else {
                break;
            };
            cw.write(&Message::Announce(a))?;
            r.entries.sent += n;
            r.streams.sent += k;
        }
        *r = Report::default();
        Ok(())
    }

    /// Queues a STREAM_CANCEL for `stream` and forgets the request. Releases
    /// nothing: chunks requested from other channels stay theirs, and what
    /// this peer was expected to push is released by the caller or its
    /// deadlines.
    pub(super) fn push_cancel(&mut self, stream: Stream) {
        self.cancel_open_race(stream);
        if let Some(r) = self.request_streams.get_mut(usize::from(stream)) {
            *r = Bin::NONE;
        }
        self.extra.push_stream(stream, StreamMessage::Cancel);
    }

    fn push_backoff(&mut self, stream: Stream, until: Time) {
        if let Some(pc) = self.push.as_mut() {
            pc.back_off(stream, until);
        }
    }

    /// Gives up on the peer's push of `x`: CANCEL, and pull leaves the
    /// chunk to the other channels for [`REQUEST_BACKOFF`], as it does a
    /// timed-out request's.
    fn give_up_push(&mut self, x: Bin, now: Time) {
        self.cancel_bins.set(x);
        self.backoff_bins.set(x);
        self.backoff_until = now + REQUEST_BACKOFF;
    }
}

impl PeerSwarmScheduler {
    /// The next push deadline, for the runner's timer.
    pub(crate) fn next_push_deadline(&self) -> Option<Time> {
        self.s.push.as_ref()?.deadlines.peek_time()
    }

    /// Records the runner's upload measurement.
    pub(crate) fn set_upload(&mut self, info: UploadInfo) {
        if let Some(p) = self.s.push.as_mut() {
            p.upload = info;
        }
    }

    /// Takes the capacity the driver knows into the upload measurement
    /// ([`UploadInfo::hint`]), the rest of it as last recorded.
    pub(crate) fn set_upload_hint(&mut self, hint: Option<u64>) {
        if let Some(p) = self.s.push.as_mut() {
            p.upload.hint = hint;
        }
    }

    /// The utilization targets admission, shedding and the seed's budget go
    /// by ([`crate::Runner::set_utilization_margin`]).
    pub(crate) fn set_utilization_targets(&mut self, targets: UtilizationTargets) {
        self.s.targets = targets;
    }

    /// Reports the upload measurement to the tap, with this swarm's
    /// committed push rate, if it changed since the last report.
    pub(crate) fn tap_upload(&mut self, committed: f64) {
        let s = &mut self.s;
        if !s.tap.is_on() {
            return;
        }
        let Some(p) = s.push.as_mut() else {
            return;
        };
        let u = p.upload;
        let sample = Upload {
            rate: u.rate,
            busy: (u.busy * 1000.0) as u64,
            capacity: u.relay_capacity().map(|c| c as u64),
            hint: u.hint,
            others: u.others as u64,
            committed: committed as u64,
            queue_delay: u.queue_delay,
        };
        if p.tapped_upload == Some(sample) {
            return;
        }
        p.tapped_upload = Some(sample);
        s.tap.emit(s.key, None, || TapKind::Upload(sample));
    }

    /// The push rate this swarm's subscriptions commit, in bytes per second:
    /// its subscribers at a subscriber's cost ([`SwarmState::stream_cost`]);
    /// 0 outside hybrid mode and before a span is stored.
    pub(crate) fn committed_push(&self) -> f64 {
        if !self.s.hybrid() {
            return 0.0;
        }
        self.s.children() as f64 * self.s.stream_cost().unwrap_or(0.0)
    }

    /// Releases the push-expected chunks whose deadline passed to pull and
    /// counts the misses; prunes parents over the miss limit.
    pub(crate) fn expire_push(&mut self, now: Time, q: &mut impl PeerTaskQueue) {
        let s = &mut self.s;
        let Some(p) = s.push.as_mut() else {
            return;
        };
        let mut released = 0u64;
        while let Some((x, due)) = p.deadlines.pop_le_at(now) {
            // The deadline the chunk was marked with, past which a recheck
            // may have kept it.
            let deadline = p.held_past.remove(&x).unwrap_or(due);
            if !p.marked.filled_at(x) {
                continue;
            }
            if s.have_bins.filled_at(x) {
                p.marked.reset(x);
                continue;
            }
            // The parent may push until DEADLINE_MAX past the chunk's first
            // announcement: pull only if a holder is expected to beat that.
            let stream = usize::from(((x.0 >> 1) & s.stream_bits) as Stream);
            let cap = s.bin_times.get(x).map(|(_, t)| t + DEADLINE_MAX);
            let parent = p
                .subs
                .get(stream)
                .and_then(|sub| sub.open.filter(|o| x >= o.start))
                .map(|o| o.peer);
            if let Some(parent) = parent
                && let Some(cap) = cap
                && now < cap
            {
                // A holder we haven't timed yet may well win.
                let pull = self
                    .channels
                    .values()
                    .filter(|c| c.peer != parent && !c.choked && c.peer_have_bins.filled_at(x))
                    .map(|c| c.answer_time.mean().unwrap_or(Duration::ZERO))
                    .min()
                    .map(|d| now + d);
                if pull.is_none_or(|t| cap + ROUTE_MARGIN < t) {
                    p.deadlines.push(x, cap.min(now + RELEASE_RECHECK));
                    if s.tap.is_on() {
                        p.held_past.insert(x, deadline);
                    }
                    continue;
                }
            }
            p.marked.reset(x);
            s.request_bins.reset(x);
            p.released.set(x);
            if s.held_log.is_some() {
                s.held_marks
                    .entry(x)
                    .or_default()
                    .released
                    .get_or_insert(now);
            }
            released += 1;
            p.stats.misses = p.stats.misses.saturating_add(1);
            // Chunks before the parent's start were expected from the one
            // it replaced.
            let stream = ((x.0 >> 1) & s.stream_bits) as Stream;
            // Pull repairs by announcements: the stream's best candidates'
            // are prompt for a span.
            if let Some(t) = p.pace_missed.get_mut(usize::from(stream)) {
                *t = (*t).max(now + PACE_MISS_SPAN);
            }
            let mut parent = None;
            let mut counted = false;
            if let Some(sub) = p.sub(stream) {
                parent = sub.open.map(|o| o.peer);
                if let Some(o) = sub.open.filter(|o| x >= o.start) {
                    counted = true;
                    sub.on_miss();
                    if let Some(c) = self.channels.get_mut(&o.peer) {
                        c.give_up_push(x, now);
                        if let Some(t) = c.push.as_mut().and_then(|pc| pc.tally(stream)) {
                            t.miss(x);
                            p.missed.insert(x, o.peer);
                        }
                    }
                }
            }
            s.tap.emit(s.key, parent, || TapKind::PushMiss {
                bin: x,
                deadline,
                first_seen: s.bin_times.get(x).map_or(Time::EPOCH, |(_, t)| t),
                counted,
                lag: p
                    .subs
                    .get(usize::from(stream))
                    .map(|sub| sub.lag.estimate())
                    .unwrap_or_default(),
            });
        }
        if released == 0 {
            return;
        }
        // Repair at once: every channel gets a write cycle to request them.
        let key = s.key;
        for &peer in self.channels.keys() {
            q.enqueue_now(peer, key);
        }
        for stream in 0..self.s.stream_count {
            let rule = self
                .s
                .push
                .as_ref()
                .and_then(|p| p.subs.get(usize::from(stream)))
                .and_then(|sub| sub.prune_rule(now));
            if let Some(rule) = rule {
                self.prune(stream, rule, now, q);
            }
        }
    }

    /// The report tick: each neighbour that asked within [`REPORT_LEASE`]
    /// is due our first copies' delays per stream, and the tallies of our
    /// other parents, at most twice the stream count of entries, the most
    /// expected first; then the delays and every tally start over.
    fn report(&mut self, now: Time, q: &mut impl PeerTaskQueue) {
        let Some(p) = self.s.push.as_mut() else {
            return;
        };
        if now < p.next_report {
            return;
        }
        p.next_report = now + REPORT_INTERVAL;
        let first: Vec<AnnounceStream> = p
            .first
            .iter_mut()
            .enumerate()
            .map(|(i, d)| AnnounceStream {
                stream: i as Stream,
                first: std::mem::take(d),
            })
            .filter(|x| x.first.n > 0)
            .collect();
        let mut tallies: Vec<(u64, PeerKey, Stream, Tally)> = Vec::new();
        for (&peer, c) in &mut self.channels {
            let named = c.id.is_some();
            let Some(pc) = c.push.as_mut() else {
                continue;
            };
            for (i, t) in pc.tally.iter_mut().enumerate() {
                let t = std::mem::take(t);
                if named && !t.is_empty() {
                    let expected = t.hits.saturating_add(t.misses);
                    tallies.push((expected, peer, i as Stream, t));
                }
            }
        }
        if tallies.is_empty() && first.is_empty() {
            return;
        }
        tallies.sort_by(|a, b| b.0.cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        let askers: Vec<PeerKey> = self
            .channels
            .iter()
            .filter(|(_, c)| {
                c.handshake_received && c.push.as_ref().is_some_and(|pc| pc.asks_reports(now))
            })
            .map(|(&peer, _)| peer)
            .collect();
        let cap = 2 * usize::from(self.s.stream_count);
        for asker in askers {
            let mut r = Report::default();
            for x in &first {
                r.streams.push(x.byte_len(), |b| x.encode(b));
            }
            for &(_, parent, stream, t) in tallies.iter().filter(|x| x.1 != asker).take(cap) {
                let Some(id) = self.channels.get(&parent).and_then(|c| c.id.as_deref()) else {
                    continue;
                };
                let e = t.entry(stream, id);
                r.entries.push(e.byte_len(), |b| e.encode(b));
            }
            if let Some(pc) = self
                .channels
                .get_mut(&asker)
                .and_then(|c| c.push.as_mut())
                .filter(|_| r.streams.left() || r.entries.left())
            {
                pc.report = r;
                q.enqueue(asker, self.s.key);
            }
        }
    }

    /// Cancels the stream's parent for misses, by `rule` (silent, lossy).
    fn prune(&mut self, stream: Stream, rule: (bool, bool), now: Time, q: &mut impl PeerTaskQueue) {
        let s = &mut self.s;
        let Some(p) = s.push.as_mut() else {
            return;
        };
        let Some(sub) = p.sub(stream) else {
            return;
        };
        let Some(parent) = sub.open.take() else {
            return;
        };
        s.tap.emit(s.key, Some(parent.peer), || TapKind::Pruned {
            stream,
            why: sub.prune_why(rule, &parent, now),
        });
        note_parent(&mut s.parent_log, s.key, stream, None, ParentWhy::Prune);
        let last_hit = sub.last_hit;
        p.open = p.open.saturating_sub(1);
        p.stats.pruned = p.stats.pruned.saturating_add(1);
        p.next_check = now;
        if let Some(c) = self.channels.get_mut(&parent.peer) {
            c.push_cancel(stream);
            let backoff = c.push.as_mut().map_or(PRUNE_BACKOFF, |pc| {
                pc.prune_backoff(stream, parent.since, last_hit)
            });
            c.push_backoff(stream, now + backoff);
            q.enqueue_now(parent.peer, s.key);
        }
        self.drop_parent(stream, Some((parent, now)), q);
    }

    /// With the held log on, names `peer` the source of the chunks of `b`
    /// just stored ([`super::log::Held`]): pushed by the stream's open parent, an
    /// answer to a request of ours ([`super::log::HeldHow::Answer`]: one
    /// still out to `peer`, or one to `peer` that timed out at most
    /// [`REQUEST_BACKOFF`] before, a fixed window), or other data.
    pub(super) fn held_from(&mut self, peer: PeerKey, b: Bin) {
        let PeerSwarmScheduler { s, channels } = self;
        let stream_bits = s.stream_bits;
        let push = s.push.as_ref();
        let Some(log) = s.held_log.as_mut() else {
            return;
        };
        let Some(c) = channels.get(&peer) else {
            return;
        };
        let (l, r) = b.base();
        for h in log.iter_mut().rev().take(64) {
            if h.bin < l || h.bin > r || h.peer.is_some() {
                continue;
            }
            let stream = ((h.bin.0 >> 1) & stream_bits) as usize;
            let parent = push
                .and_then(|p| p.subs.get(stream))
                .and_then(|sub| sub.open.filter(|o| h.bin >= o.start))
                .map(|o| o.peer);
            let late = c
                .expired
                .get(&h.bin)
                .is_some_and(|&t| t <= h.at && h.at <= t + REQUEST_BACKOFF);
            let asked = c.request_times.get(h.bin).is_some() || late;
            h.peer = Some(peer);
            h.parent = parent;
            h.rtt = crate::controller::RequestController::rtt(&c.controller);
            h.how = if asked {
                super::log::HeldHow::Answer
            } else if parent == Some(peer) {
                super::log::HeldHow::Push
            } else {
                super::log::HeldHow::Other
            };
        }
    }

    /// After the open parent of `stream` went away: its expected chunks go
    /// to pull, and it is no longer the stream's source. If it is still a
    /// neighbour (`parent`, and when it went), we give up its pushes of
    /// those due from it.
    fn drop_parent(
        &mut self,
        stream: Stream,
        parent: Option<(Parent, Time)>,
        q: &mut impl PeerTaskQueue,
    ) {
        let s = &mut self.s;
        if s.streams
            .get(usize::from(stream))
            .is_some_and(|st| st.source.is_some())
        {
            s.reset_stream_source(stream);
        }
        // The stream grafts again: every neighbour's HAVEs are prompt at
        // once, and for a review span from the next check.
        if let Some(p) = s.push.as_mut() {
            p.pace_review = Time::EPOCH;
            for c in self.channels.values_mut() {
                c.ask_pace(HavePace::Prompt, s.key, q);
            }
        }
        let cancel =
            parent.and_then(|(o, now)| self.channels.get_mut(&o.peer).map(|c| (o.start, c, now)));
        if s.release_marked(stream, parent.map(|(_, t)| t), cancel) > 0 {
            for &peer in self.channels.keys() {
                q.enqueue_now(peer, s.key);
            }
        }
    }

    /// Hybrid `handle_have` bookkeeping: the peer announced chunk `b` of
    /// `stream` before we held it (`pc` is the channel's `push`).
    pub(crate) fn push_ahead(pc: &mut Option<PushChannel>, stream: usize, b: Bin) {
        if let Some(a) = pc.as_mut().and_then(|pc| pc.ahead.get_mut(stream)) {
            *a = Some(a.map_or(b, |a| a.max(b)));
        }
    }

    /// Hybrid `handle_have` bookkeeping: the peer's announcement lag for
    /// the chunk's stream (`pc` is the channel's `push`).
    pub(crate) fn push_have_lag(
        pc: &mut Option<PushChannel>,
        stream: usize,
        lag: Duration,
        now: Time,
    ) {
        if let Some(l) = pc.as_mut().and_then(|pc| pc.have_lag.get_mut(stream)) {
            l.update(lag, now);
        }
    }

    /// Hybrid `handle_have` bookkeeping at a seed: the peer announced a
    /// chunk of `stream` we published (`pc` is the channel's `push`).
    pub(crate) fn push_announced(pc: &mut Option<PushChannel>, stream: usize, now: Time) {
        if let Some(t) = pc.as_mut().and_then(|pc| pc.announced.get_mut(stream)) {
            *t = now;
        }
    }

    /// Hybrid `handle_data` bookkeeping for the one-way delays of verified
    /// data whose unit was `signed`: each chunk of a `new` bin is a first
    /// copy of its stream (outside a backlog), and the repair of a miss
    /// counted against a parent.
    fn push_delays(&mut self, b: Bin, new: bool, signed: Option<Time>, now: Time) {
        let s = &mut self.s;
        let (Some(signed), Some(p)) = (signed.filter(|_| new), s.push.as_mut()) else {
            return;
        };
        let ms = one_way_delay(signed, now);
        let backlog = s.backlog;
        let (mut x, r) = b.base();
        while x <= r {
            let bin = x;
            x += 2;
            let stream = ((bin.0 >> 1) & s.stream_bits) as Stream;
            if !backlog.is_some_and(|bl| bin >= bl.from && bin < bl.to)
                && let Some(d) = p.first.get_mut(usize::from(stream))
            {
                d.sample(ms);
            }
            if let Some(parent) = p.missed.remove(&bin)
                && let Some(t) = self
                    .channels
                    .get_mut(&parent)
                    .and_then(|c| c.push.as_mut())
                    .and_then(|pc| pc.tally(stream))
            {
                t.repairs.sample(ms);
            }
        }
    }

    /// Hybrid `handle_data` bookkeeping for verified data whose unit was
    /// `signed`: one-way delays, hits, late pushes, the parent's push
    /// delay, and unsolicited pushes.
    pub(crate) fn push_data(
        &mut self,
        peer: PeerKey,
        b: Bin,
        new: bool,
        signed: Option<Time>,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) {
        self.push_delays(b, new, signed, now);
        let delay = signed.map(|t| one_way_delay(t, now));
        let Some(c) = self.channels.get_mut(&peer) else {
            return;
        };
        let s = &mut self.s;
        let stream_bits = s.stream_bits;
        let mut first = s.bin_time(b);
        if first == Time::EPOCH {
            first = now;
        }
        let unit = s.unit_of(b);
        let frame = s.frame;
        let Some(p) = s.push.as_mut() else {
            return;
        };
        let (mut x, r) = b.base();
        while x <= r {
            let bin = x;
            x += 2;
            if c.request_times.get(bin).is_some() {
                // A pull answer.
                continue;
            }
            let stream = ((bin.0 >> 1) & stream_bits) as Stream;
            let Some(sub) = p.subs.get_mut(usize::from(stream)) else {
                continue;
            };
            if sub.open.is_some_and(|o| o.peer == peer && bin >= o.start) {
                if let (Some(frame), Some(pc)) = (frame, c.push.as_mut()) {
                    pc.reads().read.on_push(unit, frame, now);
                }
                let lag = now - first;
                sub.lag.update(lag, now);
                sub.pushes = sub.pushes.saturating_add(1);
                let tally = c.push.as_mut().and_then(|pc| pc.tally(stream));
                if p.released.filled_at(bin) {
                    p.stats.late = p.stats.late.saturating_add(1);
                    if let Some(t) = tally {
                        t.late = t.late.saturating_add(1);
                    }
                    s.tap
                        .emit(s.key, Some(peer), || TapKind::PushLate { bin, lag });
                } else if new {
                    p.stats.hits = p.stats.hits.saturating_add(1);
                    sub.on_hit(now);
                    if let Some(t) = tally {
                        t.hit(delay);
                    }
                    s.tap
                        .emit(s.key, Some(peer), || TapKind::PushHit { bin, lag });
                }
            } else if sub.pending.is_some_and(|o| o.peer == peer)
                || sub.open.is_some_and(|o| o.peer == peer)
            {
                // Pushes racing the STREAM_OPEN, or before the start.
            } else {
                p.stats.unsolicited = p.stats.unsolicited.saturating_add(1);
                s.tap
                    .emit(s.key, Some(peer), || TapKind::PushUnsolicited { bin });
                // A peer pushing a stream we don't take from it: a lost
                // STREAM_CANCEL, or an old parent. Cancel again, rate
                // limited.
                if let Some(pc) = c.push.as_mut()
                    && let Some(at) = pc.cancel_at.get_mut(usize::from(stream))
                    && now - *at >= UNSOLICITED_CANCEL_INTERVAL
                {
                    *at = now;
                    c.extra.push_stream(stream, StreamMessage::Cancel);
                    q.enqueue_now(peer, s.key);
                }
            }
        }
    }

    /// The tick of the PUSH_READs ([`crate::push_read`]): closes the units
    /// whose frames stopped, and queues the peers that push us at least
    /// [`MIN_STREAMS`] streams and have one to report, no others. O(channels),
    /// and O(streams) for each channel with one to report.
    fn run_push_reads(&mut self, now: Time, q: &mut impl PeerTaskQueue) {
        let PeerSwarmScheduler { s, channels } = self;
        for c in channels.values_mut() {
            let Some(reads) = c.push.as_mut().and_then(PushChannel::reads_made) else {
                continue;
            };
            if !reads.read.tick(now) {
                continue;
            }
            if s.streams_from(c.peer) >= MIN_STREAMS {
                reads.read.make_due();
                q.enqueue(c.peer, s.key);
            } else {
                reads.read.forget();
            }
        }
    }

    /// A PUSH_READ from `peer` ([`crate::push_read`], the parent side).
    pub(crate) fn handle_push_read(
        &mut self,
        peer: PeerKey,
        m: &codec::PushRead,
        now: Time,
    ) -> PushReadOutcome {
        if !self.s.push_read {
            return PushReadOutcome::Ignored;
        }
        let Some(pushed_to) = self.channels.get(&peer).map(|c| c.pushed_to) else {
            return PushReadOutcome::Ignored;
        };
        // Whoever was pushed to needs no look through the subscribers.
        if !pushed_to && self.subscribed(peer) == 0 {
            return PushReadOutcome::Refused;
        }
        self.channels
            .get_mut(&peer)
            .and_then(|c| c.push.as_mut())
            .and_then(PushChannel::reads_made)
            .and_then(|r| r.pushed.take(m, now))
            .map_or(PushReadOutcome::Ignored, PushReadOutcome::Taken)
    }

    /// The streams `peer` takes from us, and those we take from it.
    pub(crate) fn channel_streams(&self, peer: PeerKey) -> (usize, usize) {
        (
            usize::from(self.subscribed(peer)),
            self.s.streams_from(peer),
        )
    }

    /// Of the data of a DATA from `peer` at `b`, `len` bytes, in a hybrid
    /// swarm, the chunks that may have been pushed
    /// ([`MeterInput::Pushed`](crate::meter_log::MeterInput::Pushed)): those we
    /// have no request open for with it, and those of a stream we take or ask
    /// to take from it. The decoder bounds `b` to a frame's payload.
    pub(crate) fn maybe_pushed(
        &self,
        peer: PeerKey,
        b: Bin,
        len: usize,
    ) -> impl Iterator<Item = PushedChunk> + '_ {
        let chunk_size = self.s.chunk_size.max(1);
        let c = self.channels.get(&peer).filter(|_| self.s.hybrid());
        c.into_iter().flat_map(move |c| {
            (0..b.base_length()).filter_map(move |i| {
                let bin = Bin(b.base_left().0 + 2 * i);
                let stream = ((bin.0 >> 1) & self.s.stream_bits) as Stream;
                let requested = c.request_times.get(bin).is_some();
                let ours = |o: Parent| o.peer == peer && bin >= o.start;
                let parent = self
                    .s
                    .push
                    .as_ref()
                    .and_then(|p| p.subs.get(usize::from(stream)))
                    .is_some_and(|sub| sub.open.is_some_and(ours) || sub.pending.is_some_and(ours));
                if requested && !parent {
                    return None;
                }
                let before = usize::try_from(i).unwrap_or(usize::MAX);
                let bytes = len
                    .saturating_sub(before.saturating_mul(chunk_size))
                    .min(chunk_size);
                Some(PushedChunk {
                    unit: self.push_unit(bin),
                    stream,
                    bytes: u32::try_from(bytes).unwrap_or(u32::MAX),
                    requested,
                    parent,
                })
            })
        })
    }

    /// With PUSH_READs on, `bytes` of the payload that carried the push of
    /// `b` were written to `peer` at `now`.
    pub(crate) fn note_pushed_bytes(&mut self, peer: PeerKey, b: Bin, bytes: u64, now: Time) {
        let s = &mut self.s;
        if !s.push_read {
            return;
        }
        let unit = s.unit_of(b);
        if let Some(c) = self.channels.get_mut(&peer) {
            c.pushed_to = true;
            if let Some(pc) = c.push.as_mut() {
                pc.reads().pushed.pushed(unit, bytes, now);
            }
        }
    }

    /// Hybrid `handle_data` for data that failed verification: an expected
    /// chunk is released to pull at once, and counts as a miss if its
    /// parent sent it.
    pub(crate) fn push_invalid(&mut self, peer: PeerKey, b: Bin) {
        let s = &mut self.s;
        let tally = self.channels.get_mut(&peer).and_then(|c| c.push.as_mut());
        let stream_bits = s.stream_bits;
        let Some(p) = s.push.as_mut() else {
            return;
        };
        if !p.marked.filled_at(b) {
            return;
        }
        p.marked.reset(b);
        p.released.set(b);
        let stream = ((b.0 >> 1) & stream_bits) as Stream;
        if let Some(sub) = p.sub(stream)
            && sub.open.is_some_and(|o| o.peer == peer)
        {
            sub.on_miss();
            p.stats.misses = p.stats.misses.saturating_add(1);
            if let Some(t) = tally.and_then(|pc| pc.tally(stream)) {
                t.miss(b.base_left());
                p.missed.insert(b, peer);
            }
        }
    }

    /// Hybrid STREAM_REQUEST: admission control and the Thicket constraint.
    /// Returns whether the request was accepted, and whether it is for a
    /// stream other than our interior one; the caller then subscribes the
    /// peer.
    pub(crate) fn push_admit(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) -> (bool, bool) {
        if !self.s.hybrid() {
            return (true, false);
        }
        let subscribed = self
            .s
            .streams
            .get(usize::from(stream))
            .is_some_and(|st| st.subscribers.iter().any(|x| x.channel == peer));
        let silent = !subscribed && self.silent(peer, now);
        let granted =
            (self.adaptive_seed() && !subscribed && !silent).then(|| self.grant(peer, stream, now));
        let cost = self.s.stream_cost();
        let rate = cost.unwrap_or(0.0);
        let children = self.s.children();
        let s = &mut self.s;
        let is_seed = s.is_seed;
        let Some(st) = s.streams.get(usize::from(stream)) else {
            return (false, false);
        };
        let already = st.subscribers.iter().any(|sub| sub.channel == peer);
        let stream_children = st.subscribers.len();
        let Some(p) = s.push.as_mut() else {
            return (true, false);
        };
        let interior = is_seed || p.interior.is_none_or(|i| i == stream);
        let extra = !interior;
        let pinned = p.pin.as_ref().map(|pin| {
            pin.get(usize::from(stream))
                .is_some_and(|v| v.contains(&peer))
        });
        let target = if extra {
            s.targets.extra
        } else {
            s.targets.interior
        };
        let (ok, rule) = if already {
            (true, AdmitRule::Subscribed)
        } else if silent {
            (false, AdmitRule::Silent)
        } else {
            // A reading prices nothing without a subscriber's cost.
            match (
                pinned.or(granted.map(|g| g.ok)),
                p.upload.relay_capacity().filter(|_| cost.is_some()),
            ) {
                (Some(ok), _) => (
                    ok,
                    match (pinned, granted) {
                        (None, Some(g)) => g.rule,
                        _ => AdmitRule::Pin,
                    },
                ),
                (None, None) => (
                    !extra && stream_children < UNMEASURED_FANOUT,
                    AdmitRule::Unmeasured,
                ),
                (None, Some(cap)) => {
                    let committed = children as f64 * rate + p.upload.others;
                    (committed + rate <= cap * target, AdmitRule::Measured)
                }
            }
        };
        let why = || Admission {
            rule,
            extra,
            upload_rate: p.upload.rate,
            committed: (children as f64 * rate + p.upload.others) as u64,
            others: p.upload.others as u64,
            stream_rate: rate as u64,
            capacity: p.upload.relay_capacity().map(|c| c as u64),
            target_permille: (target * 1000.0).round() as u64,
            stream_children: stream_children as u64,
            holders: granted.map_or(0, |g| g.holders as u64),
            copies: granted.map_or(0, |g| g.copies as u64),
            held: granted.map_or(0, |g| g.held as u64),
            per_holder: granted.map_or(0, |g| g.per_holder as u64),
        };
        if let Some(l) = s.seed_log.as_mut() {
            l.decide(
                now,
                Some(peer),
                SeedDecisionKind::Request(SeedRequest {
                    stream,
                    granted: ok,
                    rule,
                    subscribers: stream_children,
                    holders: granted.map(|g| g.holders),
                    copies: granted.map(|g| g.copies),
                    held: granted.map(|g| g.held),
                    per_holder: granted.map(|g| g.per_holder).filter(|&n| n != usize::MAX),
                }),
            );
        }
        if ok {
            s.tap.emit(s.key, Some(peer), || TapKind::Admitted {
                stream,
                why: why(),
            });
            if !is_seed && p.interior.is_none() {
                p.interior = Some(stream);
            }
            p.stats.accepted = p.stats.accepted.saturating_add(1);
            return (true, extra);
        }
        s.tap.emit(s.key, Some(peer), || TapKind::Rejected {
            stream,
            why: why(),
        });
        p.stats.rejected = p.stats.rejected.saturating_add(1);
        self.close_subscriber(peer, stream, SeedClose::Declined, now, q);
        (false, extra)
    }

    /// Whether `peer` has announced nothing and sent nothing valid for
    /// [`SILENT`] since we first sent it a chunk, or sent nothing valid for
    /// as long since we first asked it for one, [`SILENT_UNANSWERED`] of
    /// our requests timing out meanwhile: it takes no push from us.
    pub(crate) fn silent(&self, peer: PeerKey, now: Time) -> bool {
        let quiet = |t: Time| !t.is_nil() && now - t >= SILENT;
        self.channels.get(&peer).is_some_and(|c| {
            quiet(c.quiet_since) || (quiet(c.asked_since) && c.unanswered >= SILENT_UNANSWERED)
        })
    }

    /// The streams `peer` takes from us as a subscriber.
    pub(crate) fn subscribed(&self, peer: PeerKey) -> u16 {
        let n = self
            .s
            .streams
            .iter()
            .filter(|st| st.subscribers.iter().any(|x| x.channel == peer))
            .count();
        u16::try_from(n).unwrap_or(u16::MAX)
    }

    /// Whether `peer` has a channel in the swarm that isn't
    /// [`silent`](Self::silent).
    pub(crate) fn heard(&self, peer: PeerKey, now: Time) -> bool {
        self.channels.contains_key(&peer) && !self.silent(peer, now)
    }

    /// Closes the subscriptions of the peers gone [`silent`](Self::silent).
    fn close_silent(&mut self, now: Time, q: &mut impl PeerTaskQueue) {
        let mut gone: Vec<(PeerKey, Stream)> = Vec::new();
        for (i, st) in self.s.streams.iter().enumerate() {
            for sub in &st.subscribers {
                if self.silent(sub.channel, now) {
                    gone.push((sub.channel, i as Stream));
                }
            }
        }
        for (peer, stream) in gone {
            self.s.tap.emit(self.s.key, Some(peer), || TapKind::Shed {
                stream,
                why: Shed::Silent,
            });
            self.close_subscriber(peer, stream, SeedClose::Silent, now, q);
        }
    }

    /// Ends `peer`'s subscription to `stream`, if any, with a STREAM_CLOSE,
    /// at `now` (`why`, for the seed log).
    fn close_subscriber(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        why: SeedClose,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) {
        if let Some(st) = self.s.streams.get_mut(usize::from(stream)) {
            let removed = st.remove_subscriber(peer);
            self.s.subscribers_changed |= removed;
            if removed {
                let subscribers = st.subscribers.len();
                self.s
                    .seed_decide(now, Some(peer), |_| SeedDecisionKind::Closed {
                        stream,
                        why,
                        subscribers,
                    });
            }
        }
        if let Some(c) = self.channels.get_mut(&peer) {
            c.extra.push_stream(stream, StreamMessage::Close);
            q.enqueue_now(peer, self.s.key);
        }
    }

    /// Hybrid check of a STREAM_OPEN from a peer we asked: a start more
    /// than a live window past the request means nothing would ever be
    /// expected from the parent (and nothing could prune it). That counts
    /// as a decline: STREAM_CANCEL, and the peer is backed off. The window
    /// is measured from the later of the parent record's start, which an
    /// OPEN moves, and `requested`, the channel's request: an OPEN for an
    /// earlier request leaves the record's start behind the latest one.
    pub(crate) fn push_open_acceptable(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        b: Bin,
        requested: Bin,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) -> bool {
        let key = self.s.key;
        let window = self.s.live_window;
        let Some(p) = self.s.push.as_mut() else {
            return true;
        };
        let Some(sub) = p.subs.get_mut(usize::from(stream)) else {
            return true;
        };
        let asked = [sub.pending, sub.open]
            .into_iter()
            .flatten()
            .find(|x| x.peer == peer)
            .map(|x| x.start.max(requested));
        if asked.is_none_or(|a| b.0 <= a.0.saturating_add(window.0)) {
            return true;
        }
        if sub.pending.is_some_and(|x| x.peer == peer) {
            sub.pending = None;
        }
        let was_open = sub.open.filter(|x| x.peer == peer);
        if was_open.is_some() {
            sub.open = None;
            p.open = p.open.saturating_sub(1);
            note_parent(&mut self.s.parent_log, key, stream, None, ParentWhy::Prune);
        }
        p.stats.declined = p.stats.declined.saturating_add(1);
        p.next_check = now;
        self.s
            .tap
            .emit(key, Some(peer), || TapKind::Declined { stream });
        if let Some(c) = self.channels.get_mut(&peer) {
            c.push_cancel(stream);
            c.push_backoff(stream, now + PRUNE_BACKOFF);
            q.enqueue_now(peer, key);
        }
        if was_open.is_some() {
            self.drop_parent(stream, was_open.map(|o| (o, now)), q);
        }
        false
    }

    /// Hybrid STREAM_OPEN from `peer` (already checked: we asked it for the
    /// stream). A pending request becomes the parent; a switch cancels the
    /// old parent.
    pub(crate) fn push_open(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        b: Bin,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) {
        let key = self.s.key;
        let Some(p) = self.s.push.as_mut() else {
            return;
        };
        let Some(sub) = p.sub(stream) else {
            return;
        };
        if let Some(pending) = sub.pending
            && pending.peer == peer
        {
            let old = sub.open;
            sub.on_open(Parent {
                peer,
                start: b,
                since: now,
                hint: pending.hint,
            });
            p.stats.opens = p.stats.opens.saturating_add(1);
            match old {
                Some(o) if o.peer != peer => {
                    // Graft done, now prune. What the old parent was
                    // expected to push stays expected: it queued those
                    // pushes before our STREAM_CANCEL, and the deadlines
                    // still release what doesn't come.
                    p.stats.switched = p.stats.switched.saturating_add(1);
                    self.s.tap.emit(key, Some(peer), || TapKind::Switched {
                        stream,
                        from: o.peer,
                    });
                    note_parent(
                        &mut self.s.parent_log,
                        key,
                        stream,
                        Some(peer),
                        ParentWhy::Switch,
                    );
                    if let Some(c) = self.channels.get_mut(&o.peer) {
                        c.push_cancel(stream);
                        q.enqueue_now(o.peer, key);
                    }
                }
                Some(_) => {}
                None => {
                    p.open += 1;
                    note_parent(
                        &mut self.s.parent_log,
                        key,
                        stream,
                        Some(peer),
                        ParentWhy::Open,
                    );
                }
            }
            // `handle_stream_open` made the peer the stream's source.
        } else if let Some(o) = sub.open.as_mut()
            && o.peer == peer
        {
            o.start = b;
        }
    }

    /// Hybrid STREAM_CLOSE from `peer`: a declined request or a shed
    /// subscription. The peer is backed off for the stream.
    pub(crate) fn push_close(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) {
        let Some(p) = self.s.push.as_mut() else {
            return;
        };
        let Some(sub) = p.subs.get_mut(usize::from(stream)) else {
            return;
        };
        let mut lost_parent = None;
        let mut known = false;
        let mut declined = false;
        if sub.pending.is_some_and(|x| x.peer == peer) {
            sub.pending = None;
            p.stats.declined = p.stats.declined.saturating_add(1);
            declined = true;
            known = true;
        }
        if let Some(o) = sub.open.filter(|x| x.peer == peer) {
            sub.open = None;
            p.open = p.open.saturating_sub(1);
            p.stats.shed = p.stats.shed.saturating_add(1);
            lost_parent = Some(o);
            known = true;
        }
        if !known {
            return;
        }
        let key = self.s.key;
        if declined {
            self.s
                .tap
                .emit(key, Some(peer), || TapKind::Declined { stream });
        }
        if lost_parent.is_some() {
            self.s
                .tap
                .emit(key, Some(peer), || TapKind::ShedBy { stream });
            note_parent(&mut self.s.parent_log, key, stream, None, ParentWhy::Shed);
        }
        p.next_check = now;
        if let Some(c) = self.channels.get_mut(&peer) {
            if let Some(r) = c.request_streams.get_mut(usize::from(stream)) {
                *r = Bin::NONE;
            }
            c.push_backoff(stream, now + DECLINE_BACKOFF);
        }
        if lost_parent.is_some() {
            self.drop_parent(stream, lost_parent.map(|o| (o, now)), q);
        }
    }

    /// Hybrid `close_channel`: the peer's subscriptions on our side end.
    pub(crate) fn push_close_channel(&mut self, peer: PeerKey, q: &mut impl PeerTaskQueue) {
        let Some(p) = self.s.push.as_mut() else {
            return;
        };
        let mut lost = Vec::new();
        for (i, sub) in p.subs.iter_mut().enumerate() {
            if sub.pending.is_some_and(|x| x.peer == peer) {
                sub.pending = None;
            }
            if sub.open.is_some_and(|x| x.peer == peer) {
                sub.open = None;
                p.open = p.open.saturating_sub(1);
                p.stats.shed = p.stats.shed.saturating_add(1);
                lost.push(i as Stream);
            }
        }
        p.next_check = Time::EPOCH;
        for stream in lost {
            note_parent(
                &mut self.s.parent_log,
                self.s.key,
                stream,
                None,
                ParentWhy::Lost,
            );
            self.drop_parent(stream, None, q);
        }
    }

    /// `Runner::request_stream` in hybrid mode: ask `peer` for the stream
    /// (it replaces a pending request; the open parent stays until the new
    /// one opens).
    pub(crate) fn push_subscribe(&mut self, peer: PeerKey, stream: Stream, start: Bin) -> bool {
        let Some(p) = self.s.push.as_mut() else {
            return false;
        };
        let Some(sub) = p.subs.get_mut(usize::from(stream)) else {
            return false;
        };
        let old = sub.pending.replace(Parent {
            peer,
            start,
            since: Time::NIL,
            hint: LagEwma::default(),
        });
        p.stats.requests_sent = p.stats.requests_sent.saturating_add(1);
        if let Some(o) = old
            && o.peer != peer
            && let Some(c) = self.channels.get_mut(&o.peer)
        {
            c.push_cancel(stream);
        }
        if let Some(c) = self.channels.get_mut(&peer) {
            c.add_stream_request(stream, start);
        }
        true
    }

    /// `Runner::cancel_stream` in hybrid mode.
    pub(crate) fn push_unsubscribe(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) -> bool {
        let Some(p) = self.s.push.as_mut() else {
            return false;
        };
        let Some(sub) = p.subs.get_mut(usize::from(stream)) else {
            return false;
        };
        if sub.pending.is_some_and(|x| x.peer == peer) {
            sub.pending = None;
        }
        let was_open = sub.open.filter(|x| x.peer == peer);
        if was_open.is_some() {
            sub.open = None;
            p.open = p.open.saturating_sub(1);
            note_parent(
                &mut self.s.parent_log,
                self.s.key,
                stream,
                None,
                ParentWhy::Prune,
            );
        }
        if let Some(c) = self.channels.get_mut(&peer) {
            c.push_cancel(stream);
            c.push_backoff(stream, now + DECLINE_BACKOFF);
        }
        if was_open.is_some() {
            self.drop_parent(stream, was_open.map(|o| (o, now)), q);
        }
        true
    }

    /// The best peer to take `stream` from: the lowest announcement lag
    /// among peers that announced it recently, and its newest chunk we hold
    /// or a newer one before we held it (no loops), aren't backed off, and
    /// aren't our own subscribers for it.
    fn best_candidate(
        &self,
        stream: Stream,
        exclude: Option<PeerKey>,
        now: Time,
    ) -> Option<(PeerKey, Duration)> {
        let st = self.s.streams.get(usize::from(stream))?;
        let i = usize::from(stream);
        let mut best: Option<(PeerKey, Duration)> = None;
        for (&peer, c) in &self.channels {
            if Some(peer) == exclude {
                continue;
            }
            if st.subscribers.iter().any(|sub| sub.channel == peer) {
                continue;
            }
            let Some(m) = candidate_lag(c, i, st.head, now) else {
                continue;
            };
            if best.is_none_or(|(_, b)| m < b) {
                best = Some((peer, m));
            }
        }
        best
    }

    /// A seed asks prompt HAVEs of the neighbours it pushes to (their
    /// frames back carry the acknowledgements of its pushes) and lazy ones
    /// of the rest: it times its neighbours by their reports, and reads
    /// from their HAVEs only that they announce ([`SILENT`]), which the
    /// lazy hold leaves in time.
    fn seed_pace(&mut self, q: &mut impl PeerTaskQueue) {
        let pushed = pushed_to(&self.s.streams);
        let key = self.s.key;
        for c in self.channels.values_mut() {
            let pace = match pushed.binary_search(&c.peer) {
                Ok(_) => HavePace::Prompt,
                Err(_) => HavePace::Lazy,
            };
            c.ask_pace(pace, key, q);
        }
    }

    /// The pace a viewer asks of each neighbour's HAVEs, at a parent check.
    /// Prompt from every neighbour while a stream has no open parent (it
    /// grafts by their lags, which a lazy pace leaves high), and in the
    /// spans of reviews, prunes and lost parents. Otherwise prompt from a
    /// neighbour we push to (its frames back carry the acknowledgements of
    /// our pushes, which a quiet reverse path leaves to the transport's
    /// delayed-ACK timer), one that is an open or pending parent (the
    /// switch test reads its announcements), a contender (on a stream with
    /// an open parent, a candidate the graft would weigh whose announcement
    /// lag is under the parent's announcement or push lag plus
    /// [`PACE_MARGIN`]), or one of the [`PACE_FALLBACK_K`] best candidates
    /// of a stream within [`PACE_MISS_SPAN`] of a miss (pull repairs by
    /// them), the stream's parents aside. Lazy from the rest. A stream
    /// within its miss span with no candidate but its parents makes every
    /// neighbour prompt, so its repairs can't starve. O(streams × channels)
    /// (a stream has at most a subscriber per channel).
    fn check_pace(&mut self, now: Time, q: &mut impl PeerTaskQueue) {
        let PeerSwarmScheduler { s, channels } = self;
        let Some(p) = s.push.as_mut() else {
            return;
        };
        if p.pace_review.is_nil() {
            p.pace_review = now + PACE_REVIEW;
        } else if now >= p.pace_review {
            p.pace_review = now + PACE_REVIEW;
            p.pace_prompt_until = p.pace_prompt_until.max(now + PACE_REVIEW_SPAN);
        }
        let p = &*p;
        let mut all = now < p.pace_prompt_until || p.subs.iter().any(|sub| sub.open.is_none());
        // The best candidates of each stream that repairs. Bound:
        // PACE_FALLBACK_K per stream.
        let mut best: Vec<PeerKey> = Vec::new();
        for (i, sub) in p.subs.iter().enumerate() {
            let missed = p.pace_missed.get(i).is_some_and(|&t| now < t);
            if all || !missed {
                continue;
            }
            let head = s.streams.get(i).and_then(|st| st.head);
            let parents = [sub.open, sub.pending];
            // The lowest lags so far, lowest first, ties in channel order.
            let mut top: Vec<(Duration, PeerKey)> = Vec::with_capacity(PACE_FALLBACK_K + 1);
            for (&peer, c) in channels.iter() {
                if parents.iter().flatten().any(|x| x.peer == peer) {
                    continue;
                }
                let Some(l) = candidate_lag(c, i, head, now) else {
                    continue;
                };
                let at = top.partition_point(|&(m, _)| m <= l);
                if at < PACE_FALLBACK_K {
                    top.insert(at, (l, peer));
                    top.truncate(PACE_FALLBACK_K);
                }
            }
            if top.is_empty() {
                all = true;
            }
            best.extend(top.iter().map(|&(_, peer)| peer));
        }
        // Per stream with an open parent: the parent, and the lag a
        // contender must come under. Bound: one per stream.
        let bars: Vec<Option<(PeerKey, Duration)>> = p
            .subs
            .iter()
            .enumerate()
            .map(|(i, sub)| {
                let open = sub.open?;
                let have = channels
                    .get(&open.peer)
                    .and_then(|c| c.push.as_ref())
                    .and_then(|pc| pc.have_lag.get(i))
                    .filter(|l| l.fresh(now))
                    .map(|l| l.mean());
                let push = (sub.pushes >= 4).then(|| sub.lag.mean());
                let bar = have.max(push)?;
                Some((open.peer, bar + PACE_MARGIN))
            })
            .collect();
        let pushed = pushed_to(&s.streams);
        let key = s.key;
        for (&peer, c) in channels.iter_mut() {
            let child = pushed.binary_search(&peer).is_ok();
            let parent = p.subs.iter().any(|sub| {
                [sub.open, sub.pending]
                    .iter()
                    .flatten()
                    .any(|x| x.peer == peer)
            });
            let contender = || {
                bars.iter().enumerate().any(|(i, bar)| {
                    bar.is_some_and(|(open, bar)| {
                        open != peer
                            && s.streams.get(i).is_some_and(|st| {
                                candidate_lag(c, i, st.head, now).is_some_and(|l| l < bar)
                            })
                    })
                })
            };
            let pace = if all || child || parent || best.contains(&peer) || contender() {
                HavePace::Prompt
            } else {
                HavePace::Lazy
            };
            c.ask_pace(pace, key, q);
        }
    }

    /// Reports a parent check of `stream` that did `action`: the
    /// candidates [`PeerSwarmScheduler::best_candidate`] weighs, the parent
    /// excluded, and why it passed over the others.
    #[allow(clippy::too_many_arguments)]
    fn tap_choice(
        &mut self,
        stream: Stream,
        parent: Option<PeerKey>,
        action: ParentAction,
        votes: u32,
        parent_have: Option<Duration>,
        parent_push: Option<Duration>,
        now: Time,
    ) {
        let PeerSwarmScheduler { s, channels } = self;
        if !s.tap.is_on() {
            return;
        }
        let i = usize::from(stream);
        let Some(st) = s.streams.get(i) else {
            return;
        };
        let mut c = ParentChoice {
            action,
            parent,
            best: None,
            runner_up: None,
            unready: 0,
            subscriber: 0,
            backed_off: 0,
            stale: 0,
            behind: 0,
            votes: votes.into(),
            parent_have,
            parent_push,
        };
        for (&peer, ch) in channels.iter() {
            if Some(peer) == parent {
                continue;
            }
            if !ch.handshake_received || ch.choked {
                c.unready += 1;
                continue;
            }
            if st.subscribers.iter().any(|sub| sub.channel == peer) {
                c.subscriber += 1;
                continue;
            }
            let Some(pc) = ch.push.as_ref() else {
                c.unready += 1;
                continue;
            };
            if pc.backoff.get(i).is_some_and(|&t| t > now) {
                c.backed_off += 1;
                continue;
            }
            let Some(lag) = pc.have_lag.get(i).filter(|l| l.fresh(now)) else {
                c.stale += 1;
                continue;
            };
            if !pc.ahead_of(i, st.head) {
                c.behind += 1;
                continue;
            }
            let m = lag.mean();
            if c.best.is_none_or(|(_, b)| m < b) {
                c.runner_up = c.best;
                c.best = Some((peer, m));
            } else if c.runner_up.is_none_or(|(_, r)| m < r) {
                c.runner_up = Some((peer, m));
            }
        }
        let chosen = c.best.map(|b| b.0);
        s.tap.emit(s.key, chosen, || TapKind::ParentChoice {
            stream,
            choice: c,
        });
    }

    /// Sends a STREAM_REQUEST for `stream` to `peer`.
    fn graft(&mut self, peer: PeerKey, stream: Stream, now: Time, q: &mut impl PeerTaskQueue) {
        let hint = self
            .channels
            .get(&peer)
            .and_then(|c| c.push.as_ref())
            .and_then(|pc| pc.have_lag.get(usize::from(stream)))
            .copied()
            .unwrap_or_default();
        let s = &mut self.s;
        let from = s.have_bin_max.max(s.peer_max_have_bin);
        let start = next_stream_bin(from, stream, s.stream_count);
        let Some(p) = s.push.as_mut() else {
            return;
        };
        let Some(sub) = p.subs.get_mut(usize::from(stream)) else {
            return;
        };
        sub.pending = Some(Parent {
            peer,
            start,
            since: now,
            hint,
        });
        sub.switch_votes = 0;
        p.stats.requests_sent = p.stats.requests_sent.saturating_add(1);
        if let Some(c) = self.channels.get_mut(&peer) {
            c.add_stream_request(stream, start);
            q.enqueue_now(peer, s.key);
        }
    }

    /// The hybrid part of `Run`: parent selection and switching, request
    /// timeouts, shedding, and the interior stream's idle release.
    pub(crate) fn run_push(&mut self, now: Time, q: &mut impl PeerTaskQueue) {
        if !self.s.hybrid() {
            return;
        }
        if self.s.push_read {
            self.run_push_reads(now, q);
        }
        self.close_silent(now, q);
        if self.adaptive_seed() {
            self.ramp_first_wave(now);
            self.answer_deferred(now, q);
            self.ask_reports(now, q);
            self.check_allocation(now, q);
        } else {
            self.shed(now, q);
        }
        self.release_idle_interior(now);
        // The seed has every chunk first: it is a parent only.
        if self.s.is_seed {
            self.seed_pace(q);
            return;
        }
        self.report(now, q);

        let due = self.s.push.as_ref().is_some_and(|p| now >= p.next_check);
        if !due || !self.s.first_chunk_set {
            return;
        }
        if let Some(p) = self.s.push.as_mut() {
            p.next_check = now + PARENT_CHECK_INTERVAL;
        }
        for stream in 0..self.s.stream_count {
            self.check_parent(stream, now, q);
        }
        self.check_pace(now, q);
    }

    fn check_parent(&mut self, stream: Stream, now: Time, q: &mut impl PeerTaskQueue) {
        let key = self.s.key;
        let Some(sub) = self
            .s
            .push
            .as_mut()
            .and_then(|p| p.subs.get_mut(usize::from(stream)))
        else {
            return;
        };
        if let Some(pending) = sub.pending.as_mut() {
            if pending.since.is_nil() {
                pending.since = now;
            }
            if now - pending.since <= OPEN_TIMEOUT {
                return;
            }
            let pending = *pending;
            sub.pending = None;
            if let Some(p) = self.s.push.as_mut() {
                p.stats.open_timeouts = p.stats.open_timeouts.saturating_add(1);
            }
            self.s
                .tap
                .emit(key, Some(pending.peer), || TapKind::OpenTimeout {
                    stream,
                    waited: now - pending.since,
                });
            if let Some(c) = self.channels.get_mut(&pending.peer) {
                c.push_cancel(stream);
                c.push_backoff(stream, now + DECLINE_BACKOFF);
                q.enqueue_now(pending.peer, key);
            }
        }
        let Some(sub) = self
            .s
            .push
            .as_ref()
            .and_then(|p| p.subs.get(usize::from(stream)))
        else {
            return;
        };
        match sub.open {
            None => {
                let best = self.best_candidate(stream, None, now);
                let action = if best.is_some() {
                    ParentAction::Graft
                } else {
                    ParentAction::None
                };
                self.tap_choice(stream, None, action, 0, None, None, now);
                if let Some((peer, _)) = best {
                    self.graft(peer, stream, now, q);
                }
            }
            Some(parent) => {
                // Graft onto a peer that is closer to the source than the
                // parent (it announces sooner), or much faster than the
                // parent's pushes arrive. Comparing a bystander's
                // announcements with the parent's pushes alone would keep
                // finding a "faster" peer: a parent's pushes queue behind
                // its other children's, a bystander's HAVEs don't.
                let held = !parent.since.is_nil() && now - parent.since < SWITCH_HOLD;
                let push = (sub.pushes >= 4).then(|| sub.lag.mean());
                let have = self
                    .channels
                    .get(&parent.peer)
                    .and_then(|c| c.push.as_ref())
                    .and_then(|pc| pc.have_lag.get(usize::from(stream)))
                    .filter(|l| l.fresh(now))
                    .map(|l| l.mean());
                let better = (!held)
                    .then(|| self.best_candidate(stream, Some(parent.peer), now))
                    .flatten()
                    .filter(|&(_, l)| {
                        have.is_some_and(|h| l + SWITCH_MARGIN.max(h / 4) < h)
                            || push.is_some_and(|p| l + SLOW_PARENT_MARGIN.max(p / 4) < p)
                    });
                let Some(sub) = self
                    .s
                    .push
                    .as_mut()
                    .and_then(|p| p.subs.get_mut(usize::from(stream)))
                else {
                    return;
                };
                let (action, votes) = match better {
                    Some(_) => {
                        sub.switch_votes += 1;
                        let v = sub.switch_votes;
                        let a = if v >= SWITCH_CHECKS {
                            ParentAction::Switch
                        } else {
                            ParentAction::Vote
                        };
                        (Some(a), v)
                    }
                    None => {
                        let v = std::mem::take(&mut sub.switch_votes);
                        ((v > 0).then_some(ParentAction::Reset), v)
                    }
                };
                if let Some(a) = action {
                    self.tap_choice(stream, Some(parent.peer), a, votes, have, push, now);
                }
                if action == Some(ParentAction::Switch)
                    && let Some((peer, _)) = better
                {
                    self.graft(peer, stream, now, q);
                }
            }
        }
    }

    /// Closes subscribers while the uplink is saturated: enough to bring
    /// the committed push rate under the interior target, extra streams
    /// first, newest first.
    fn shed(&mut self, now: Time, q: &mut impl PeerTaskQueue) {
        let rate = self.s.stream_cost().unwrap_or(0.0);
        let children = self.s.children();
        let s = &mut self.s;
        let Some(p) = s.push.as_mut() else {
            return;
        };
        let targets = s.targets;
        if children == 0 || now < p.next_shed || p.upload.busy < targets.shed || p.pin.is_some() {
            return;
        }
        let Some(cap) = p.upload.relay_capacity() else {
            return;
        };
        // Pull answers don't count: closing a subscriber turns its pushes
        // into pulls, so it can't relieve them. Each swarm sheds its share
        // of the node's excess.
        let committed = children as f64 * rate;
        let total = committed + p.upload.others;
        let excess = total - cap * targets.interior;
        if excess <= 0.0 || total <= 0.0 {
            return;
        }
        let excess = excess * committed / total;
        let n = if rate > 0.0 {
            ((excess / rate).ceil() as usize).clamp(1, children)
        } else {
            1
        };
        let (busy, others) = (p.upload.busy, p.upload.others);
        p.next_shed = now + SHED_INTERVAL;
        p.stats.sheds_sent = p.stats.sheds_sent.saturating_add(n as u64);

        let mut victims: Vec<(bool, Time, Stream, PeerKey)> = s
            .streams
            .iter()
            .enumerate()
            .flat_map(|(i, st)| {
                st.subscribers
                    .iter()
                    .map(move |sub| (sub.extra, sub.since, i as Stream, sub.channel))
            })
            .collect();
        // Extra streams first, then the newest.
        victims.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        for &(_, _, stream, peer) in victims.iter().take(n) {
            self.close_subscriber(peer, stream, SeedClose::Saturated, now, q);
            let key = self.s.key;
            self.s.tap.emit(key, Some(peer), || TapKind::Shed {
                stream,
                why: Shed::Saturated {
                    busy: (busy * 1000.0) as u64,
                    committed: total as u64,
                    others: others as u64,
                    capacity: cap as u64,
                    excess: excess as u64,
                    count: n as u64,
                },
            });
        }
    }

    fn release_idle_interior(&mut self, now: Time) {
        let s = &mut self.s;
        if s.is_seed {
            return;
        }
        let Some(p) = s.push.as_mut() else {
            return;
        };
        let Some(i) = p.interior else {
            return;
        };
        let idle = s
            .streams
            .get(usize::from(i))
            .is_none_or(|st| st.subscribers.is_empty());
        if !idle {
            p.interior_idle_since = Time::NIL;
        } else if p.interior_idle_since.is_nil() {
            p.interior_idle_since = now;
        } else if now - p.interior_idle_since > INTERIOR_IDLE {
            p.interior = None;
            p.interior_idle_since = Time::NIL;
        }
    }

    /// Hybrid GC: forget expectations, releases and cancels behind the
    /// window.
    pub(crate) fn gc_push(&mut self, window_start: Bin) {
        let Some(p) = self.s.push.as_mut() else {
            return;
        };
        p.marked.reset_before(window_start);
        p.released.reset_before(window_start);
        p.missed = p.missed.split_off(&window_start);
        for pc in self.channels.values_mut().filter_map(|c| c.push.as_mut()) {
            pc.cancelled.reset_before(window_start);
        }
        if let Some(l) = self.s.seed_log.as_mut() {
            l.forget_before(window_start);
        }
    }

    /// Hybrid CANCEL at `now`: the peer doesn't want `b` from us, so a push
    /// of it is dropped. Bins behind our window or more than a live window
    /// past our newest chunk are ignored.
    pub(crate) fn push_cancelled(&mut self, peer: PeerKey, b: Bin, window_start: Bin, now: Time) {
        let s = &self.s;
        let ok = crate::peer_bin_ok(b, s.window)
            && b.base_left() >= window_start
            && b.base_right().0 <= s.have_bin_max.0.saturating_add(s.live_window.0);
        if !ok {
            return;
        }
        if let Some(pc) = self.channels.get_mut(&peer).and_then(|c| c.push.as_mut()) {
            pc.cancelled.set(b);
            if let Some(l) = self.s.seed_log.as_mut() {
                let bits = self.s.stream_bits;
                l.cancel(peer, b, |x| ((x.0 >> 1) & bits) as Stream, now);
            }
        }
    }

    /// Hybrid `Reset`: a new stream starts; every subscription ends. A pin
    /// stays.
    pub(crate) fn reset_push(&mut self, now: Time) {
        let streams = usize::from(self.s.stream_count);
        if let Some(p) = self.s.push.as_mut() {
            for (i, sub) in p.subs.iter().enumerate() {
                if sub.open.is_some() {
                    note_parent(
                        &mut self.s.parent_log,
                        self.s.key,
                        i as Stream,
                        None,
                        ParentWhy::Lost,
                    );
                }
            }
            let stats = p.stats;
            let pin = p.pin.take();
            *p = PushState::new(streams, now, p.next_report);
            p.stats = stats;
            p.pin = pin;
        }
        for c in self.channels.values_mut() {
            if c.push.is_some() {
                c.push = Some(PushChannel::new(streams));
            }
        }
    }

    /// Hybrid write-time check: a push that waited too long, or of a
    /// chunk the child announced or cancelled since, is dropped.
    pub(crate) fn push_unwanted(&mut self, peer: PeerKey, b: Bin, t: Time, now: Time) -> bool {
        if self.s.push.is_none() {
            return false;
        }
        if is_stale(t, now) {
            self.drop_stale_push(peer, b, t, now);
            return true;
        }
        let Some(p) = self.s.push.as_mut() else {
            return false;
        };
        let key = self.s.key;
        let Some(c) = self.channels.get(&peer) else {
            return false;
        };
        if c.peer_have_bins.filled_at(b) {
            p.stats.suppressed = p.stats.suppressed.saturating_add(1);
            self.s
                .tap
                .emit(key, Some(peer), || TapKind::PushSuppressed { bin: b });
            self.seed_push_dropped(peer, b, t, SendFate::Suppressed, now);
            return true;
        }
        if c.push.as_ref().is_some_and(|pc| pc.cancelled.filled_at(b)) {
            p.stats.suppressed = p.stats.suppressed.saturating_add(1);
            self.s
                .tap
                .emit(key, Some(peer), || TapKind::PushCancelled { bin: b });
            self.note_push(peer, b, t, seed::PushFate::Cancelled, now);
            self.seed_push_dropped(peer, b, t, SendFate::Cancelled, now);
            return true;
        }
        false
    }

    /// Drops the push of `b` to `peer`, queued at `t`, for waiting longer
    /// than [`PUSH_STALE`]: at write time, or when a STREAM_REQUEST queues
    /// its chunk afresh.
    pub(crate) fn drop_stale_push(&mut self, peer: PeerKey, b: Bin, t: Time, now: Time) {
        let key = self.s.key;
        if let Some(p) = self.s.push.as_mut() {
            p.stats.stale_drops = p.stats.stale_drops.saturating_add(1);
        }
        self.s
            .tap
            .emit(key, Some(peer), || TapKind::PushStale { bin: b, queued: t });
        self.note_push(peer, b, t, seed::PushFate::Stale, now);
        self.seed_push_dropped(peer, b, t, SendFate::Stale, now);
    }

    /// With the seed log on, the push of `b` to `peer`, queued at `t`,
    /// dropped unwritten as `fate`.
    fn seed_push_dropped(&mut self, peer: PeerKey, b: Bin, t: Time, fate: SendFate, now: Time) {
        let PeerSwarmScheduler { s, channels } = self;
        s.seed_sent(
            peer,
            channels.get(&peer),
            b,
            t,
            PeerPriority::High,
            fate,
            0,
            now,
        );
    }

    /// Push/pull state for diagnostics and tests.
    pub(crate) fn push_stats(&self) -> PushStats {
        let s = &self.s;
        let mut out = PushStats {
            mode: s.mode,
            children: s.children(),
            ..Default::default()
        };
        if let Some(p) = s.push.as_ref() {
            let c = p.stats;
            out.parents = p.subs.iter().map(|x| x.open.map(|o| o.peer)).collect();
            out.parent_lag = p
                .subs
                .iter()
                .map(|x| x.open.map(|_| (x.lag.mean(), x.lag.deadline())))
                .collect();
            out.upload_rate = p.upload.rate;
            out.upload_busy_permille = (p.upload.busy * 1000.0) as u32;
            out.upload_capacity = p.upload.relay_capacity().map_or(0, |c| c as u64);
            out.upload_queue_delay = p.upload.queue_delay;
            out.interior = if s.is_seed { None } else { p.interior };
            out.expected = c.expected;
            out.hits = c.hits;
            out.misses = c.misses;
            out.late = c.late;
            out.unsolicited = c.unsolicited;
            out.requests_sent = c.requests_sent;
            out.opens = c.opens;
            out.declined = c.declined;
            out.open_timeouts = c.open_timeouts;
            out.shed = c.shed;
            out.pruned = c.pruned;
            out.switched = c.switched;
            out.accepted = c.accepted;
            out.rejected = c.rejected;
            out.sheds_sent = c.sheds_sent;
            out.stale_drops = c.stale_drops;
            out.suppressed = c.suppressed;
            if let Some(a) = p.alloc.as_ref() {
                a.push_stats(&mut out);
            }
        }
        out.pace_channels = self.channels.len();
        let lazy = |p: HavePace| usize::from(p == HavePace::Lazy);
        for c in self.channels.values() {
            out.have_lazy_out += lazy(c.pace_out);
            out.have_lazy_in += lazy(c.pace_in);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utilization_targets_scale_together_under_their_caps() {
        let constants = UtilizationTargets {
            interior: INTERIOR_UTILIZATION,
            extra: EXTRA_UTILIZATION,
            shed: SHED_UTILIZATION,
            alloc: seed::ALLOC_UTILIZATION,
        };
        // Margin 1 is the constants, bit for bit, and so is a margin that
        // isn't positive and finite.
        assert_eq!(UtilizationTargets::default(), constants);
        for m in [1.0, 0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(UtilizationTargets::scaled(m), constants, "{m}");
        }
        for m in [0.1, 0.6, 0.9, 1.1, 1.2, 1.3, 1.5, 2.0, 3.0] {
            let t = UtilizationTargets::scaled(m);
            for (got, base) in [
                (t.interior, INTERIOR_UTILIZATION),
                (t.extra, EXTRA_UTILIZATION),
                (t.alloc, seed::ALLOC_UTILIZATION),
            ] {
                assert_eq!(got, (base * m).min(MAX_UTILIZATION), "{m}");
                assert!(got > 0.0 && got <= MAX_UTILIZATION, "{m}: {got}");
            }
            assert_eq!(t.shed, (SHED_UTILIZATION * m).min(SATURATED_READING));
            assert!(t.extra <= t.interior, "{m}: {t:?}");
            let ordered = m < SATURATED_READING / INTERIOR_UTILIZATION;
            assert_eq!(t.interior < t.shed, ordered, "{m}: {t:?}");
        }
        // A ceiling arm's ends, 0.6 and 1.3: each target scales, and at 1.3
        // the shed target is held to what a saturated uplink reads at every
        // phase, 0.95, where 0.9 × 1.3 would be 1.17.
        let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
        let lo = UtilizationTargets::scaled(0.6);
        assert!(near(lo.interior, 0.42) && near(lo.extra, 0.3));
        assert!(near(lo.shed, 0.54) && near(lo.alloc, 0.42));
        let hi = UtilizationTargets::scaled(1.3);
        assert!(near(hi.interior, 0.91) && near(hi.extra, 0.65));
        assert!(hi.shed == SATURATED_READING && near(hi.alloc, 0.91));
        assert!(near(SATURATED_READING, 0.95));
        // The shed target reaches its cap at 0.95 / 0.9, the interior target
        // passes it at 0.95 / 0.7, and the shares reach theirs at 1 / 0.7.
        let capped = UtilizationTargets::scaled(SATURATED_READING / SHED_UTILIZATION + 0.01);
        assert!(capped.shed == SATURATED_READING && capped.interior < capped.shed);
        let top = UtilizationTargets::scaled(1.0 / INTERIOR_UTILIZATION + 0.01);
        assert_eq!(
            (top.interior, top.alloc),
            (MAX_UTILIZATION, MAX_UTILIZATION)
        );
        assert!(top.extra < top.interior && top.shed < top.interior);
    }

    #[test]
    fn next_stream_bin_steps_to_the_stream() {
        // 4 streams: chunk i is stream i % 4, bin 2i.
        assert_eq!(next_stream_bin(Bin(0), 0, 4), Bin(8));
        assert_eq!(next_stream_bin(Bin(0), 1, 4), Bin(2));
        assert_eq!(next_stream_bin(Bin(6), 3, 4), Bin(14));
        assert_eq!(next_stream_bin(Bin(6), 0, 4), Bin(8));
        assert_eq!(next_stream_bin(Bin(10), 0, 1), Bin(12));
    }

    #[test]
    fn deadlines_follow_the_parent() {
        let t = Time::from_unix_millis(1_000);
        let mut l = LagEwma::default();
        assert_eq!(l.deadline(), DEADLINE_INITIAL);
        for _ in 0..50 {
            l.update(Duration::from_millis(40), t);
        }
        // A steady 40 ms: the peak (40) times 1.25, plus the margin.
        assert_eq!(l.deadline(), Duration::from_millis(100));

        // A sawtooth (a munro's pushes leaving in a burst, 0..320 ms every
        // 500 ms): the deadline covers the top of the tooth.
        let mut l = LagEwma::default();
        let mut now = t;
        for _ in 0..20 {
            for i in 0..64i64 {
                l.update(
                    Duration::from_millis(i * 5),
                    now + Duration::from_millis(i * 5),
                );
            }
            now += Duration::from_millis(500);
        }
        assert!(
            l.deadline() >= Duration::from_millis(400),
            "{}",
            l.deadline()
        );

        for _ in 0..50 {
            l.update(Duration::from_secs(5), now);
        }
        assert_eq!(l.deadline(), DEADLINE_MAX);
    }

    #[test]
    fn misses_prune() {
        let t = |ms: i64| Time::from_unix_millis(1_000_000 + ms);
        let open = |s: &mut Subscription| {
            s.on_open(Parent {
                peer: PeerKey::default(),
                start: Bin(0),
                since: t(0),
                hint: LagEwma::default(),
            })
        };
        // A silent parent: pruned once nothing came for PRUNE_SILENCE.
        let mut s = Subscription::default();
        open(&mut s);
        for _ in 0..20 {
            s.expected += 1;
            s.on_miss();
        }
        assert!(s.prune_rule(t(900)).is_none());
        assert!(s.prune_rule(t(1000)).is_some());

        // A lost frame (a burst of 14 misses) between hits doesn't prune,
        // and neither do scattered misses (1 in 25).
        let mut s = Subscription::default();
        open(&mut s);
        for i in 0..2000i64 {
            s.expected += 1;
            if i % 25 == 0 || (500..514).contains(&i) {
                s.on_miss();
            } else {
                s.on_hit(t(i));
            }
            assert!(s.prune_rule(t(i)).is_none(), "{i}");
        }

        // Missing every other chunk does, once the parent had its chance.
        let mut s = Subscription::default();
        open(&mut s);
        let mut pruned = None;
        for i in 0..400i64 {
            s.expected += 1;
            if i % 2 == 0 {
                s.on_miss();
            } else {
                s.on_hit(t(i * 10));
            }
            if pruned.is_none() && s.prune_rule(t(i * 10)).is_some() {
                pruned = Some(i * 10);
            }
        }
        assert_eq!(pruned, Some(2000));
    }

    #[test]
    fn a_pruned_parent_is_backed_off_by_what_it_pushed_and_how_often() {
        let t = Time::from_unix_millis(1_000);
        let s = Duration::SECOND;
        let mut pc = PushChannel::new(2);
        // Nothing pushed (a liar): the full backoff, doubling at each prune,
        // at most three times.
        let liar: Vec<Duration> = (0..5).map(|_| pc.prune_backoff(0, t, t)).collect();
        assert_eq!(liar, [10, 20, 40, 80, 80].map(|x| s * x));
        // Pushes, then misses: a short backoff, doubling likewise; per stream.
        assert_eq!(pc.prune_backoff(1, t, t + s), PRUNE_BACKOFF_PUSHED);
        assert_eq!(pc.prune_backoff(1, t, t + s), PRUNE_BACKOFF_PUSHED * 2);
        // A parent that served over SERVED_SPAN starts over.
        assert_eq!(
            pc.prune_backoff(1, t, t + SERVED_SPAN),
            PRUNE_BACKOFF_PUSHED
        );
        assert_eq!(
            pc.prune_backoff(0, t, t + SERVED_SPAN),
            PRUNE_BACKOFF_PUSHED
        );
    }
}
