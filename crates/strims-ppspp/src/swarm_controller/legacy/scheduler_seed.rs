// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What a hybrid seed pushes to whom ([`SeedPolicy`]).
//!
//! A seed receives no data, so reciprocity weighs its peers alike, and
//! every neighbour's graft prefers it: it announces first. Its admission
//! alone therefore places its pushes, by accepting, declining and closing
//! STREAM_REQUESTs; an adaptive seed's only message of its own asks its
//! neighbours for reports.
//!
//! # Adaptive allocation
//!
//! The seed's measured upload pays for some whole copies of the stream. It
//! pushes them to that many *holders*, the neighbours with the shortest
//! round trip to it, and declines everyone else: a holder's requests are
//! accepted for every stream, so its copy is whole. Near holders have each
//! chunk soonest and relay it from about where the seed would, multiplying
//! its uplink; a whole copy at few peers keeps the trees shallow. The
//! round trip includes the last mile, so mobile and satellite links rank
//! behind wired ones nearby.
//!
//! - **Budget.** K stream slots (one subscriber of one stream each) are
//!   what [`ALLOC_UTILIZATION`] of the measured upload capacity carries at
//!   a subscriber's cost, once the store rate has been measured for
//!   [`ALLOC_MEASURE`] (the capacity is the reading of the node's meter,
//!   [`crate::upload_meter`]); they pay for K / streams
//!   copies, and at least one: every chunk leaves the seed once at least,
//!   and one no holder carries leaves it as answers, to each neighbour that
//!   asks before another has it, several times what its push would cost.
//!   The slots past the whole copies push nothing: a seed that writes more
//!   reads a higher capacity, and once its uplink falls under that load its
//!   links can read no queue for seconds, so what it would push there is the
//!   headroom that carries it until the budget falls. It falls only once it
//!   is [`OVER_BUDGET`] too high. A reading of the busy time leaves out the
//!   time data waited only for links that hold it back
//!   (`UploadInfo::for_budget`): a neighbour whose own downlink can't take
//!   what it's sent, or that reads slowly, backs up its own queue, not the
//!   uplink.
//!   Pull answers take what pushes leave of the uplink, so neither they nor
//!   the time the uplink is busy with them bound it:
//!   [`SeedQos::ByAllocation`] puts them behind the pushes.
//! - **Window.** The copies are at most a window, and at most the
//!   budget's copies once it is measured. The window starts at one copy.
//!   Until the budget is measured and the window first cut, each request
//!   raises it to what [`ALLOC_UTILIZATION`] of the measured capacity pays
//!   for at the store rate since the first chunk, which reads high while
//!   the first munros arrive: the first wave, every neighbour asking for
//!   every stream, is what places whole copies.
//!
//!   Without a known capacity, until the node's meter shows the uplink, that
//!   reading means nothing: buffers below the runner take a fresh stream's
//!   data at once, so the busy time reads near zero and the capacity at up to
//!   20 times the uplink, and a wave sized from it lands megabytes below the
//!   runner that every holder's pushes then wait behind. The busy time's meter
//!   shows it once it was busy, the uplink meter, however busy the runner, once
//!   it reads units that a holder reported in time, or a queue on the uplink;
//!   before, the reading is the busy time's of either. The first wave ramps
//!   instead, as a transport's slow start: it opens [`FIRST_WAVE_UNKNOWN`]
//!   copies and every [`RAMP_STEP`] doubles them while the links' latest
//!   excess stays under half [`RAMP_QUEUE`], or adds one under it (HyStart++'s
//!   conservative growth). It holds while pushes wait in the runner
//!   ([`RAMP_BUSY`]) or a copy has no subscribed holder, and grows no further
//!   than the reading pays for (it over-reads a load buffers hide, never
//!   under-reads one it saw). The requests its copies don't cover wait up to
//!   [`PENDING_MAX`]. A queue past [`RAMP_QUEUE`] for [`RAMP_OVER`] steps ends
//!   it at the copies the links delivered (their delivery rates summed, over
//!   the store rate a copy takes), half at least and one fewer at most, where doubling
//!   stops; once the budget is measured, or with a copy at every
//!   neighbour, the window takes over. Half is a slow start's answer to a
//!   doubling that overshot; a ramp whose last step was smaller, or an
//!   uplink that keeps up but queues each burst of the stream, would shed
//!   holders it carries.
//!
//!   From then on the window follows the pushes. Each check reads, per
//!   holder, the shortest wait of the pushes written to it or dropped
//!   because it cancelled them (they waited all the same) since the last
//!   check, which stays long only while its queue never empties between
//!   munro bursts, and its stale drops; pushes queued before the window
//!   last changed don't count. A holder is behind past
//!   [`PUSH_WAIT_TARGET`], and overloaded past [`PUSH_WAIT_OVERLOAD`] or
//!   after a stale drop.
//!   - While the uplink is busy the shed target of the time
//!     ([`SHED_UTILIZATION`] at margin 1, [`UtilizationTargets`]) and
//!     more than half the holders pushed to are overloaded, the window
//!     halves (at least one copy), and doubling stops there (at two copies
//!     at least).
//!   - With no majority behind and pushes written, it grows to at most
//!     twice the holders with a subscription at this check and the last,
//!     however idle the uplink reads: as a congestion window grows only
//!     while it limits what's sent (RFC 7661), a wave of neighbours asking
//!     at once can at most double a load that kept up for a check. Socket
//!     buffers hide a load from the busy time until they fill, so idle time
//!     read with copies to spare shows nothing about them. It doubles until
//!     the first cut, then takes one copy per [`WINDOW_PROBE`].
//!
//!   A holder that is slow by its own path, or stops reading, leaves the
//!   window alone while the uplink has room or most holders keep up. A
//!   child's STREAM_CANCEL is its own decision and counts for nothing.
//!   Without [`SeedQos::ByAllocation`] a holder's share of the uplink is
//!   the same whatever the copies, so its waits tell nothing about them:
//!   the window is the first wave's size, then the budget's copies. Where the
//!   uplink meter has read nothing it stays as it is.
//! - **Holders.** A neighbour that asks while there are fewer holders than
//!   copies becomes one, so the first to ask hold the stream. One without
//!   a subscription is pending: it keeps its copy for [`HOLDER_GRACE`]
//!   after it joined or last asked, then gives it back (a holder that gave
//!   up every subscription frees only its own copy). Holders rank by the
//!   reporters that saw them relay (when most of a quorum saw them serve;
//!   see Served holders), then by round trip. At each check the subscribed
//!   holders past the copies go, the last ranked first, and free copies go
//!   to the nearest neighbours that asked within the grace. With none free,
//!   the first ranked of those, ranked the same way, is given one if it
//!   ranks ahead of the last holder kept: more reporters saw it relay, or
//!   as many and its round trip is [`NEAR_MARGIN`] (or a tenth) shorter.
//!   That holder gives its copy up once the new one subscribed: one move
//!   per [`ALLOC_CHECK_INTERVAL`], so jitter doesn't move the allocation
//!   and no copy goes empty. An asker that ranks behind it would be the one
//!   past the copies as soon as it subscribed. A neighbour that stops being
//!   a holder loses all its subscriptions (STREAM_CLOSE).
//! - **Spilling.** A whole copy rides one transport connection, whose rate
//!   is its window over a round trip that queues at both ends' uplinks (a
//!   relaying holder's own queue delays the acknowledgements): behind a
//!   seed whose uplink pays for a copy or two, a holder's pushes can stand
//!   seconds below the runner while the uplink has room. Each check reads
//!   how far each holder's link's least round trip since the last check
//!   stood above its smallest: the queue all its pushes waited behind. A
//!   holder whose link read [`SPILL_QUEUE`] while its least delivery rate
//!   (the path measure's) since the last check fell short of its streams'
//!   data rate (a link that keeps carrying its streams reads a queue only
//!   as latency, as when its acknowledgements wait behind the holder's own
//!   relaying) at [`SPILL_CHECKS`] checks in a row while no queue stood
//!   below the runner node-wide, by the node's meter, and the window held
//!   (the uplink isn't what is full) spills: it may hold half the streams it
//!   could, and half again at each check its link still reads behind. Only while the window holds
//!   a single copy, past the first wave: that copy rides one connection,
//!   which must win half the uplink and more against every answer's; with
//!   more copies each carries less of it, and a window that cuts copies
//!   would strand the satellites of those it drops, whose subtrees in a
//!   sparse mesh then starve. A stream it spills stays with it until a
//!   *satellite* subscribed to it, the first neighbour to ask for it that
//!   isn't barred, has room, and holds no more of our streams than any
//!   other with room that asked within [`HOLDER_GRACE`]; then the holder's
//!   subscription closes (make-before-break). The rest of a capped holder's
//!   copy spills too, the streams fewest hold first, so the copy stays
//!   whole across it and its satellites. A satellite takes no copy, takes
//!   no more streams once its own link reads behind so, and goes once it
//!   held nothing for [`HOLDER_GRACE`]. When its holder leaves, a capped
//!   holder whose copy lacks the stream takes it over, or else the next
//!   holder to join while a copy is free, which then holds only the rest;
//!   otherwise its streams close. A holder whose link read clear for
//!   [`SPILL_HOLD`] may hold one more stream, which it takes back from its
//!   satellite the same way. A holder with spilled streams keeps its place
//!   against nearer neighbours, and its copy stays before the others when
//!   the copies fall: its link's queue reads as distance. The readings are
//!   the seed's own; a holder that delays its echoes spills only its own
//!   streams. Where the links deliver, nothing spills and the copies are
//!   whole.
//! - **Released streams.** A holder that cancels a stream of its copy
//!   (it pruned us while our pushes were late) keeps its copy, and backs
//!   off the stream for longer than our queue takes to drain: the stream
//!   would go unpushed meanwhile, and everyone else would be declined. So
//!   while no one else takes the stream from us, the next neighbour to ask
//!   that is no farther than the farthest holder (one that ranks among
//!   them) holds it as a satellite, until the holder asks for it again and
//!   takes it back. A holder that joins in the released one's place takes
//!   none of its releases over.
//! - **Silent holders.** A holder announces what it is pushed. Each check
//!   samples the first push written to each holder since the last; at the
//!   check after next, at least [`ANNOUNCE_TIMEOUT`] later, the holder's
//!   HAVEs must cover it. One that didn't at [`SILENT_CHECKS`] checks in a
//!   row is barred: its copy goes, and it holds none for [`HOLDER_BAR`],
//!   doubling with each bar. Both the pushes and the HAVEs are the seed's
//!   own observations.
//! - **Served holders.** A holder must also serve, which only other
//!   nodes' observations can show. The seed asks every neighbour for
//!   reports every [`ASK_INTERVAL`]; a viewer's report says, per parent and
//!   stream, how many pushes came on time, came late or missed, the oldest
//!   chunk it missed, and the one-way delays ([`Delays`]) of the hits and
//!   of the misses' repairs (their first copies, from whomever they came);
//!   and per stream, the delays of its first copies from anyone. A delay
//!   runs from the chunk's signing, by the seed's clock, to its arrival, by
//!   the reporter's: the rules compare only one reporter's delays with each
//!   other, so its clock's offset from the seed's drops out. An entry from reporter R
//!   about P on stream s counts only if the seed's own observations, and
//!   R's own delays, allow it:
//!   1. R takes s from someone other than the seed, and P takes s from the
//!      seed: what is judged is P's relay of the seed's copy. A report
//!      about R itself is invalid.
//!   2. R announces s ([`CANDIDATE_FRESHNESS`](super::CANDIDATE_FRESHNESS)),
//!      so a free rider's reports count for nothing.
//!   3. R's first copies of s arrive on average no more than
//!      [`REPORT_JITTER`] before P's hits: the hits are first copies P
//!      relayed, and R can't have the rest of s much sooner unless it takes
//!      s from elsewhere.
//!   4. An entry with more misses than hits shows them in R's delays: the
//!      repairs arrive on average at least [`DEADLINE_MARGIN`] after the
//!      hits, as a child's do that pulled what its parent missed past the
//!      deadline.
//!
//!   Rules 3 and 4 read R's delays on s over the current [`REPORT_BUCKET`]
//!   and the one before: its first copies, and P's hits and repairs from
//!   R's counted entries and this one. Without hits there is nothing in R's
//!   clock to hold the others against, and the entry counts: a holder that
//!   relays nothing has no hits at its children, and its own delays, the
//!   only other reference, run by its clock. A rule whose delays R didn't
//!   give passes.
//!
//!   So the subject has no say in whether the entries about it count. A
//!   reporter's delays of its own first copies gate only its own entries,
//!   and what it says about a parent counts only as its vote, one of a
//!   quorum. Rules 3 and 4 hold a reporter to its own story: they keep out
//!   an honest reporter's inconsistent entries and a careless liar's, not a
//!   liar that makes its numbers agree. Rules on HAVE timing would be no
//!   stronger: a reporter chooses when its HAVEs to the seed go, so it can
//!   pass any rule on them, and a subject that held back its own would rule
//!   its reporters out. HAVEs to the seed may then wait as anyone's do (see
//!   `scheduler_peer`'s hold).
//!
//!   An entry's misses count only if the oldest it names is at or past
//!   the chunk the seed's pushes of the stream to the subject started at
//!   when it last took the stream as a holder ([`Tenure`]), and its late
//!   pushes, misses first, only with them: the children of a holder that
//!   just took a stream report misses of chunks from before, which were
//!   another parent's. A reporter can so withhold its own misses, as it
//!   could by not reporting them. The subject moves its start only by
//!   giving the stream up, which leaves it unfed and its stream another
//!   holder's, and taking it again.
//!
//!   Each reporter's entries about a subject are summed over the current
//!   [`REPORT_BUCKET`] and the one before, and count as one vote once it
//!   expected [`MIN_REPORTED`] pushes. Past [`REPORT_PROBATION`] after it
//!   joined, a holder that [`REPORT_QUORUM`] reporters voted on is barred
//!   as a silent one is when most of them got less than
//!   [`UNSERVED_SHARE`] of what they expected; most getting
//!   [`SERVED_SHARE`] as hits proves it. The seed blames a holder only
//!   once its own pushes to it kept up (none stale, one written or
//!   cancelled within [`PUSH_WAIT_OVERLOAD`]) at the last [`KEPT_CHECKS`]
//!   checks, and drops the reports about it at each check until they did:
//!   children miss what the seed was slow to send. The checks before it
//!   became a holder or satellite count as kept, as it was owed nothing
//!   then: a holder that relays nothing loses its children to their prunes
//!   within a second or two, so what they report in its first checks is
//!   often all there is to judge it by. A satellite that takes a copy keeps
//!   its record. A verdict is a majority over other nodes' observations,
//!   each checked against the seed's own. A holder no reporter votes on
//!   keeps its copy.
//! - **Round trips** are each neighbour's smallest link round trip (the
//!   driver's path measure, `Runner::on_path_sample`) over the last one or
//!   two [`RTT_WINDOW`]s, which leaves out queueing.
//! - With room for every neighbour's every stream, everything is accepted.
//!
//! # Pins and uplink shares
//!
//! - **A pin** (`LegacyMut::pin_seed_allocation`) fixes the peers each stream
//!   is pushed to: their requests are accepted, everyone else's declined
//!   and every other subscriber closed, and nothing is shed.
//! - **Uplink shares.** With [`SeedQos::ByAllocation`] the runner weights
//!   each peer at least in proportion to the streams pushed to it, and the
//!   peers it pushes nothing to at the minimum: pushes leave at the rate
//!   each holder needs, and pull answers take what they leave. The weights
//!   follow each change of the seed's subscribers in the runner call that
//!   made it.
//!
//! # The seed's view
//!
//! [`SeedAllocationStats`] gives, per neighbour, the mean one-way delay of
//! its first copies per stream as its reports give them (by its clock;
//! none while the seed has room for everyone and asks for no reports),
//! whether it is barred, and its reporters and their verdict at the latest
//! check.
//!
//! # Bounds
//!
//! Per channel a fixed record, plus per stream the delays of its first
//! copies, two tallies of the subjects its reports named and where its
//! pushes started, and per holder and stream a spilled stream's satellite
//! or a release. A report costs O(entries × channels + items), and a
//! reporter's entries past [`report_entry_limit`] and items past
//! [`report_stream_limit`] per check are ignored. A check costs
//! O(channels × streams × log channels) plus the subscribers; an admission
//! O(channels).

use std::collections::{BTreeMap, BTreeSet};

use strims_base::time::{Duration, Time};
use strims_binmap::Bin;

use super::{DEADLINE_MARGIN, PRUNE_MISS_RATE, PRUNE_SILENT_MISSES, PUSH_OVERHEAD, PushChannel};
#[cfg(doc)]
use super::{SHED_UTILIZATION, UtilizationTargets};
use crate::codec::{Announce, AnnounceEntry, Delays, Stream};
use crate::meter_log::{BudgetFacts, SwarmFacts};
use crate::runner::{MAX_PEER_QOS_WEIGHT, MIN_PEER_QOS_WEIGHT, PeerKey};
use crate::swarm_controller::legacy::controller::RequestController;
use crate::swarm_controller::legacy::options::{SeedAllocation, SeedQos};
use crate::swarm_controller::legacy::scheduler::PeerTaskQueue;
use crate::swarm_controller::legacy::scheduler_peer::PeerSwarmScheduler;
use crate::swarm_controller::legacy::scheduler_peer::seed_log::{
    SeedBar, SeedClose, SeedDecisionKind, SeedWindow, WindowPhase,
};
use crate::tap::{AdmitRule, BudgetCause, HolderLeft, Shed, TapKind};
#[cfg(test)]
use crate::uplink_meter::node::SeedLoad;
use crate::upload_meter::{CapacityReading, UploadInfo};

#[cfg(doc)]
use crate::SeedPolicy;

/// How often an adaptive seed re-evaluates its allocation.
pub const ALLOC_CHECK_INTERVAL: Duration = Duration::SECOND;
/// The share of the measured upload capacity the budget spends on pushes,
/// at margin 1 ([`UtilizationTargets`]).
pub const ALLOC_UTILIZATION: f64 = 0.7;
/// How long the store rate is measured before the budget follows it, and an
/// uplink meter that took over from the busy time's is read.
pub const ALLOC_MEASURE: Duration = Duration::from_secs(2);
/// A holder whose pushes all waited longer than this between two checks
/// is behind: its queue never emptied.
pub const PUSH_WAIT_TARGET: Duration = Duration::from_millis(100);
/// ... and past this, or after a stale drop, overloaded: its pushes near
/// [`PUSH_STALE`](super::PUSH_STALE).
pub const PUSH_WAIT_OVERLOAD: Duration = Duration::from_millis(500);
/// After its first cut, the window grows by one copy at most this often:
/// each holder that leaves costs its children a backoff and a graft.
pub const WINDOW_PROBE: Duration = Duration::from_secs(10);
/// A holder's link is behind when its least round trip over a check stands
/// this far above its smallest, the wait that makes a holder's pushes
/// behind: they stood below the runner the whole check ...
pub const SPILL_QUEUE: Duration = PUSH_WAIT_TARGET;
/// ... and once it was behind at this many checks in a row with the
/// uplink unsaturated, its streams spill.
pub const SPILL_CHECKS: u8 = 2;
/// A holder whose streams spilled takes one more only once its link read
/// clear this long.
pub const SPILL_HOLD: Duration = Duration::from_secs(10);
/// A holder with no subscription keeps its copy this long after it joined
/// or last asked, and a neighbour that asked this recently may be given a
/// free copy: a declined neighbour asks again after its
/// [`DECLINE_BACKOFF`](super::DECLINE_BACKOFF).
pub const HOLDER_GRACE: Duration = Duration::from_secs(4);
/// How far the budget must fall before it is lowered.
pub const OVER_BUDGET: f64 = 0.1;
/// A cut budget is cut no longer once it has bound nothing this long: at two
/// checks in a row, so that a check's dip of the audience or the window leaves
/// it cut.
pub const CUT_UNBOUND: Duration = Duration::from_nanos(2 * ALLOC_CHECK_INTERVAL.as_nanos());
/// Without a known capacity the first wave opens this many copies: before
/// buffers below the runner fill, the meter reads many times the uplink.
pub const FIRST_WAVE_UNKNOWN: usize = 2;
/// The first wave's ramp steps this often.
pub const RAMP_STEP: Duration = Duration::from_millis(250);
/// The links' latest excess that shows a ramp step overshot ...
pub const RAMP_QUEUE: Duration = Duration::from_millis(50);
/// ... once it lasts this many steps in a row: one alone may be a
/// retransmission's delay, and holds the ramp.
pub const RAMP_OVER: u8 = 2;
/// The ramp holds while pushes waited in the runner this share of the last
/// 300 ms: a load the busy time sees.
pub const RAMP_BUSY: f64 = 0.5;
/// The ramp holds the requests its copies don't cover this long, inside
/// the child's [`OPEN_TIMEOUT`](super::OPEN_TIMEOUT), before it declines
/// them: a declined child doesn't ask again for its
/// [`DECLINE_BACKOFF`](super::DECLINE_BACKOFF).
pub const PENDING_MAX: Duration = Duration::from_millis(700);
/// How much nearer (or a tenth, if more) a neighbour must be to displace
/// a holder.
pub const NEAR_MARGIN: Duration = Duration::from_millis(5);
/// A round trip is the smallest over the current window of this length
/// and the one before.
pub const RTT_WINDOW: Duration = Duration::from_secs(10);
/// A push written to a holder is announced within this long: about ten
/// times a WAN holder's HAVE lag.
pub const ANNOUNCE_TIMEOUT: Duration = Duration::SECOND;
/// A holder that hasn't announced its sampled push at this many checks in
/// a row is silent.
pub const SILENT_CHECKS: u8 = 3;
/// A neighbour whose copy was taken back for not serving holds none for
/// this long, doubling with each bar up to [`MAX_BAR_DOUBLINGS`] times.
pub const HOLDER_BAR: Duration = Duration::from_secs(30);
/// See [`HOLDER_BAR`].
pub const MAX_BAR_DOUBLINGS: u32 = 3;
/// An adaptive seed asks each neighbour for reports this often: a lost
/// ask lapses within one [`REPORT_LEASE`](super::REPORT_LEASE).
pub const ASK_INTERVAL: Duration = Duration::from_secs(5);
/// A reporter's entries about a subject are summed over the current
/// bucket of this length and the one before.
pub const REPORT_BUCKET: Duration = Duration::from_secs(5);
/// A holder is judged by reports once it held its copy this long:
/// children graft onto a new holder over a few parent checks.
pub const REPORT_PROBATION: Duration = Duration::from_secs(3);
/// The reporters a verdict takes.
pub const REPORT_QUORUM: usize = 2;
/// A reporter votes on a subject once it expected this many pushes from
/// it: every child that pruned it for silence did.
pub const MIN_REPORTED: u64 = PRUNE_SILENT_MISSES as u64;
/// A reporter saw its parent serve when this share of the pushes it
/// expected were hits, the share a child keeps a parent at ...
pub const SERVED_SHARE: f64 = 1.0 - PRUNE_MISS_RATE;
/// ... and saw it serve nothing when less than this share arrived at all.
pub const UNSERVED_SHARE: f64 = 0.25;
/// How much sooner than its parent's hits a reporter's first copies of a
/// stream may arrive on average: about twice a WAN end's jitter.
pub const REPORT_JITTER: Duration = Duration::from_millis(40);
/// The checks in a row at which the seed's pushes to a holder kept up
/// before its reporters' misses count, those before it became a holder
/// included: a miss is tallied up to a deadline after the push was due and
/// reported up to a report interval later.
pub const KEPT_CHECKS: u32 = 3;

/// The report entries a neighbour may send per check interval: twice
/// the most an honest report holds, so a late report and the next one
/// can arrive together.
pub fn report_entry_limit(streams: u16) -> u32 {
    4 * u32::from(streams)
}

/// The same for stream items: an honest report holds one per stream.
pub fn report_stream_limit(streams: u16) -> u32 {
    2 * u32::from(streams)
}

/// What became of a push at write time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PushFate {
    Written,
    /// Dropped for waiting longer than [`PUSH_STALE`](super::PUSH_STALE).
    Stale,
    /// Dropped because the child cancelled the chunk.
    Cancelled,
}

/// A seed's record of one neighbour.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Holder {
    /// It holds a copy.
    holds: bool,
    /// When it last asked for a stream, or became a holder.
    active: Time,
    /// The smallest link round trip in the current [`RTT_WINDOW`] (its
    /// index) and in the one before.
    window: i64,
    rtt: Option<Duration>,
    rtt_before: Option<Duration>,
    /// The least link round trip since the last check, and the least
    /// delivery rate the link read (bytes per second).
    least: Option<Duration>,
    delivered: Option<u64>,
    /// It holds streams spilled from other holders: it takes no copy.
    satellite: bool,
    /// Once its streams spilled, the most it may hold; when its link last
    /// read behind; and the checks in a row it was behind with the uplink
    /// unsaturated.
    cap: Option<usize>,
    behind_at: Time,
    behind: u8,
    /// Since the last check, of the pushes queued since the window last
    /// changed: the shortest wait of one written or cancelled, and whether
    /// one went stale.
    wait: Option<Duration>,
    stale: bool,
    /// The first push written in the current check interval, and the one
    /// of the interval before: its bin, and when.
    sample: Option<(Bin, Time)>,
    due: Option<(Bin, Time)>,
    /// Checks in a row at which the due push wasn't announced.
    silent: u8,
    /// No copy before then; and how often it was barred.
    barred_until: Time,
    bars: u32,
    /// When it last became a holder.
    joined: Time,
    /// Since the last check, whatever the window: the shortest wait of a
    /// push written to it or cancelled by it, and whether one went stale.
    fed: Option<Duration>,
    starved: bool,
    /// Whether the pushes to it kept up at each recent check, the latest
    /// in the lowest bit. The checks before it last became a holder count
    /// as kept: it was owed no pushes then, so its children's misses can't
    /// be ours. A satellite was owed them, and keeps its record when it
    /// takes a copy.
    kept: u8,
    /// At the latest check: the reporters that voted on it, whether most
    /// saw it serve (`None`: too few to tell), and the median of their
    /// hits' mean one-way delay, each by its reporter's clock.
    reporters: u8,
    served: Option<bool>,
    delay: Option<Duration>,
    /// Its report entries and stream items since the last check.
    entries: u32,
    items: u32,
    /// When it is asked for reports next.
    ask_at: Time,
    /// What became of its report entries.
    reports: ReportCounters,
}

impl Holder {
    /// A round trip of the link.
    fn round_trip(&mut self, rtt: Duration, now: Time) {
        let w = now.unix_nanos() / RTT_WINDOW.as_nanos();
        if w != self.window {
            self.rtt_before = if w == self.window.saturating_add(1) {
                self.rtt
            } else {
                None
            };
            self.rtt = None;
            self.window = w;
        }
        self.rtt = Some(self.rtt.map_or(rtt, |r| r.min(rtt)));
        self.least = Some(self.least.map_or(rtt, |r| r.min(rtt)));
    }

    /// How far the link's least round trip since the last check stood
    /// above its smallest: the queue below the runner that all its pushes
    /// waited behind. Takes the least.
    fn take_queue(&mut self, now: Time) -> Option<Duration> {
        let least = self.least.take()?;
        let base = self.min_rtt(now)?;
        Some((least - base).max(Duration::ZERO))
    }

    /// A primary holder: one that holds a copy.
    fn primary(&self) -> bool {
        self.holds && !self.satellite
    }

    /// Whether it may take one more stream than `held`.
    fn room(&self, held: usize) -> bool {
        self.cap.is_none_or(|c| held < c)
    }

    fn barred(&self, now: Time) -> bool {
        now < self.barred_until
    }

    /// Bars it from holding a copy, for longer each time.
    fn bar(&mut self, now: Time) {
        self.barred_until = now + HOLDER_BAR * (1 << self.bars.min(MAX_BAR_DOUBLINGS));
        self.bars = self.bars.saturating_add(1);
        self.silent = 0;
    }

    /// It becomes a holder, or a satellite a primary one.
    fn join(&mut self, now: Time) {
        if !self.holds {
            self.kept = u8::MAX;
        }
        self.holds = true;
        self.satellite = false;
        self.active = now;
        self.joined = now;
    }

    /// Its pushes kept up at the last [`KEPT_CHECKS`] checks.
    fn kept_up(&self) -> bool {
        let mask = (1u8 << KEPT_CHECKS) - 1;
        self.kept & mask == mask
    }

    /// The smallest round trip over the current window and the one before.
    fn min_rtt(&self, now: Time) -> Option<Duration> {
        let w = now.unix_nanos() / RTT_WINDOW.as_nanos();
        if w == self.window {
            [self.rtt, self.rtt_before].into_iter().flatten().min()
        } else if w == self.window.saturating_add(1) {
            self.rtt
        } else {
            None
        }
    }
}

/// A reporter's vote on a subject: pushes it expected (hits and misses),
/// got on time, and got at all (hits and late), and the one-way delays of
/// the hits and of the misses' repairs, by the reporter's clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Votes {
    expected: u64,
    hits: u64,
    pushed: u64,
    hit_delays: Delays,
    repairs: Delays,
}

impl Votes {
    /// The vote an entry casts about a subject whose pushes of the entry's
    /// stream started at chunk `start` in its tenure: its misses count only
    /// if the oldest is at or past `start`, and otherwise neither do its
    /// late pushes, which were misses first.
    fn from_entry(e: &AnnounceEntry<'_>, start: Option<Bin>) -> Votes {
        let ours = e.oldest_miss.is_none_or(|x| start.is_some_and(|s| x >= s));
        let (misses, late) = if ours { (e.misses, e.late) } else { (0, 0) };
        Votes {
            expected: e.hits.saturating_add(misses),
            hits: e.hits,
            pushed: e.hits.saturating_add(late),
            hit_delays: e.hit_delays,
            repairs: e.repairs,
        }
    }
}

/// What a [`Buckets`] sums.
trait Summed: Copy + Default {
    fn add(&mut self, o: Self);
}

impl Summed for Votes {
    fn add(&mut self, o: Votes) {
        self.expected = self.expected.saturating_add(o.expected);
        self.hits = self.hits.saturating_add(o.hits);
        self.pushed = self.pushed.saturating_add(o.pushed);
        self.hit_delays.add(o.hit_delays);
        self.repairs.add(o.repairs);
    }
}

impl Summed for Delays {
    fn add(&mut self, o: Delays) {
        Delays::add(self, o);
    }
}

/// A sum over the current [`REPORT_BUCKET`] (its index) and the one
/// before.
#[derive(Clone, Copy, Debug, Default)]
struct Buckets<T> {
    bucket: i64,
    current: T,
    before: T,
}

impl<T: Summed> Buckets<T> {
    fn add(&mut self, v: T, now: Time) {
        let b = now.unix_nanos() / REPORT_BUCKET.as_nanos();
        if b != self.bucket {
            self.before = if b == self.bucket.saturating_add(1) {
                self.current
            } else {
                T::default()
            };
            self.current = T::default();
            self.bucket = b;
        }
        self.current.add(v);
    }

    fn window(&self, now: Time) -> T {
        let b = now.unix_nanos() / REPORT_BUCKET.as_nanos();
        let mut v = T::default();
        if b == self.bucket {
            v.add(self.current);
            v.add(self.before);
        } else if b == self.bucket.saturating_add(1) {
            v.add(self.current);
        }
        v
    }
}

/// What a reporter said about one subject on one stream, and when it last
/// did.
#[derive(Clone, Copy, Debug)]
struct HeardSlot {
    subject: PeerKey,
    votes: Buckets<Votes>,
    at: Time,
}

/// An adaptive seed's tallies of one neighbour's reports. Bound: two
/// subjects per stream, allocated at its first counted entry, a third
/// replacing the one reported least recently; and per stream the delays
/// of its own first copies, allocated at its first stream item.
#[derive(Clone, Debug, Default)]
pub(crate) struct Heard {
    slots: Vec<[Option<HeardSlot>; 2]>,
    first: Vec<Buckets<Delays>>,
}

impl Heard {
    /// A stream item: the delays of the reporter's first copies of
    /// `stream`.
    fn add_first(&mut self, streams: usize, stream: Stream, d: Delays, now: Time) {
        if self.first.is_empty() {
            self.first = vec![Buckets::default(); streams];
        }
        if let Some(b) = self.first.get_mut(usize::from(stream)) {
            b.add(d, now);
        }
    }

    /// The delays of the reporter's first copies of `stream` over the
    /// current bucket and the one before.
    fn first(&self, stream: Stream, now: Time) -> Delays {
        self.first
            .get(usize::from(stream))
            .map_or_else(Delays::default, |b| b.window(now))
    }

    /// What it said about `subject` on `stream` over the current bucket and
    /// the one before.
    fn about(&self, stream: Stream, subject: PeerKey, now: Time) -> Votes {
        self.slots
            .get(usize::from(stream))
            .into_iter()
            .flatten()
            .flatten()
            .find(|x| x.subject == subject)
            .map_or_else(Votes::default, |x| x.votes.window(now))
    }

    fn add(&mut self, streams: usize, stream: Stream, subject: PeerKey, v: Votes, now: Time) {
        if self.slots.is_empty() {
            self.slots = vec![[None; 2]; streams];
        }
        let Some(slots) = self.slots.get_mut(usize::from(stream)) else {
            return;
        };
        let i = slots
            .iter()
            .position(|x| x.is_some_and(|x| x.subject == subject))
            .or_else(|| slots.iter().position(Option::is_none))
            .unwrap_or_else(|| {
                let at = |i: usize| {
                    slots
                        .get(i)
                        .copied()
                        .flatten()
                        .map_or(Time::EPOCH, |x| x.at)
                };
                usize::from(at(1) < at(0))
            });
        let Some(slot) = slots.get_mut(i) else {
            return;
        };
        if slot.is_none_or(|x| x.subject != subject) {
            *slot = Some(HeardSlot {
                subject,
                votes: Buckets::default(),
                at: now,
            });
        }
        if let Some(x) = slot.as_mut() {
            x.votes.add(v, now);
            x.at = now;
        }
    }

    /// Forgets what it said about `subject`.
    fn forget(&mut self, subject: PeerKey) {
        for x in self.slots.iter_mut().flatten() {
            if x.is_some_and(|x| x.subject == subject) {
                *x = None;
            }
        }
    }
}

/// Where an adaptive seed's pushes of each stream to a holder started in
/// its current tenure, the time since it last became a holder: the start
/// of its latest subscription to the stream, the first chunk the seed
/// pushed it since it last took the stream. Its children's misses of
/// earlier chunks aren't its own: it relayed them from another parent, or
/// not at all, before its tenure or while the stream was cancelled or
/// spilled, and a child counts a miss up to a deadline after its chunk was
/// due and reports it up to a report interval later, so its first reports
/// after a take carry them. A time can't tell them apart, as a liar's
/// children report a second or two into its subscription; the oldest missed
/// chunk an entry names can. A repeat request while subscribed moves
/// nothing, so a holder can't void its children's misses by asking again
/// from a newer chunk. Bound: one per stream, allocated at the first
/// subscription.
#[derive(Clone, Debug, Default)]
pub(crate) struct Tenure {
    /// Per stream; `Bin::NONE` before a subscription.
    start: Vec<Bin>,
}

impl Tenure {
    /// Where the pushes of `stream` started.
    fn start(&self, stream: Stream) -> Option<Bin> {
        self.start
            .get(usize::from(stream))
            .copied()
            .filter(|b| !b.is_none())
    }

    /// A subscription to `stream` from `b`, a take if it wasn't subscribed
    /// (`taken`): the start, unless a repeat request's.
    fn subscribed(&mut self, streams: usize, stream: Stream, b: Bin, taken: bool) {
        if self.start.is_empty() {
            self.start = vec![Bin::NONE; streams];
        }
        if let Some(s) = self.start.get_mut(usize::from(stream))
            && (taken || s.is_none())
        {
            *s = b;
        }
    }
}

/// One check interval's evidence for the [`Window`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Signals {
    /// Holders with a push written or dropped as stale, and those of them
    /// behind and overloaded.
    pub(crate) pushed: usize,
    pub(crate) behind: usize,
    pub(crate) overloaded: usize,
    /// Holders with a subscription.
    pub(crate) in_use: usize,
    /// The uplink was busy at least the shed target of the time
    /// ([`UtilizationTargets::shed`], [`SHED_UTILIZATION`] at margin 1).
    pub(crate) saturated: bool,
}

/// The slow start's window; see the module docs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Window {
    /// Whole copies, at least one.
    copies: usize,
    /// Doubling stops here: `usize::MAX` until the first cut.
    ssthresh: usize,
    /// When the window last changed: earlier pushes don't count.
    since: Time,
    /// Past the first cut, when it may grow by one copy next.
    probe_at: Time,
    /// The holders with a subscription at the last check.
    in_use: usize,
}

impl Window {
    fn new(now: Time) -> Window {
        Window {
            copies: 1,
            ssthresh: usize::MAX,
            since: now,
            probe_at: Time::NIL,
            in_use: 0,
        }
    }

    /// A check's update with the interval's signals, to at most `cap`
    /// copies. True if the window changed.
    fn update(&mut self, s: Signals, cap: usize, now: Time) -> bool {
        let before = self.copies;
        let majority = s.behind.saturating_mul(2) > s.pushed;
        // Copies in use at this check and the last: a wave of neighbours
        // that asked since hasn't shown what it costs yet.
        let lead = s.in_use.min(self.in_use).saturating_mul(2);
        self.in_use = s.in_use;
        if s.saturated && s.overloaded.saturating_mul(2) > s.pushed {
            // At one copy the cut changes nothing, so doubling may still
            // take the next step.
            self.ssthresh = (self.copies / 2).max(2);
            self.copies = (self.copies / 2).max(1);
            self.probe_at = now + WINDOW_PROBE;
        } else if !majority && s.pushed > 0 && self.copies < lead {
            if self.copies < self.ssthresh {
                self.copies = self.copies.saturating_mul(2).min(self.ssthresh).min(lead);
            } else if now >= self.probe_at {
                self.copies = self.copies.saturating_add(1);
                self.probe_at = now + WINDOW_PROBE;
            }
        }
        self.set(self.copies.min(cap), before, now)
    }

    /// Without uplink shares by allocation: the window is `cap` copies. A
    /// holder's share is then the same whatever the copies, so its waits
    /// tell nothing about them.
    fn track(&mut self, cap: usize, now: Time) -> bool {
        let before = self.copies;
        self.set(cap, before, now)
    }

    fn set(&mut self, copies: usize, before: usize, now: Time) -> bool {
        self.copies = copies.max(1);
        let changed = self.copies != before;
        if changed {
            self.since = now;
        }
        changed
    }
}

/// An adaptive seed's state; see the module docs.
#[derive(Debug)]
pub(crate) struct Allocator {
    next_check: Time,
    /// When the store rate was first seen (`NIL` before).
    measuring_since: Time,
    /// When the meter there is, one that starts blank, took over from another
    /// ([`start_meter`](Allocator::start_meter)). `NIL` of the busy time's, and
    /// of one that was there from the start.
    meter_since: Time,
    /// Once measured, the budget in stream slots.
    measured: bool,
    budget: usize,
    /// A check lowered the measured budget for its capacity reading, to fewer
    /// whole copies than it paid for, and would have at the `rate` it was set
    /// at too ([`Allocator::cuts`]). Until the budget binds nothing for
    /// [`CUT_UNBOUND`]. The uplink meter alone goes by it, at a node without
    /// another hybrid swarm, so the other swarms' load is none of it.
    lowered: bool,
    /// The stream rate (bytes per second) the budget was last set at.
    rate: f64,
    /// When the budget last bound the copies ([`binds`](Allocator::binds)).
    bound_at: Time,
    /// The capacity reading (bytes per second) the latest check measured
    /// `budget` from:
    /// [`seed_capacity`](super::UploadInfo::seed_capacity) over the
    /// budget's busy time ([`for_budget`](super::UploadInfo::for_budget)).
    /// Zero until measured.
    capacity: u64,
    /// The least latest excess of the last second that reading's growth
    /// was read from ([`latest_floor`](super::UploadInfo::latest_floor)):
    /// `None` until measured, where it read no fresh round trips, and where
    /// no growth bounds it.
    latest_floor: Option<Duration>,
    /// The copies in effect, and the streams a holder may take: all of
    /// them once the budget is measured, any number before.
    copies: usize,
    streams: usize,
    window: Window,
    /// Room for every neighbour's every stream.
    unconstrained: bool,
    stats: AllocCounters,
    /// The first wave: the most copies the window opened before the
    /// budget was measured, and the capacity reading (bytes per second)
    /// that sized them.
    first_wave: usize,
    first_wave_capacity: u64,
    /// The first wave ramps: its capacity reading means nothing yet. Once it
    /// has, the reading sizes no wave ([`Allocator::ramped`]).
    ramping: bool,
    ramped: bool,
    /// Ramp steps in a row that read a queue below the runner.
    over: u8,
    next_step: Time,
    /// STREAM_REQUESTs the ramp's copies don't cover yet, oldest first.
    /// Bound: one per neighbour and stream.
    pending: Vec<Pending>,
    /// Streams spilled from a holder whose link fell behind: by the holder
    /// and stream, the satellite that took it, once one did. Bound: one per
    /// holder and stream.
    spilled: BTreeMap<(PeerKey, Stream), Option<PeerKey>>,
    /// Streams of their copies that holders cancelled and no one else
    /// takes from us, until a satellite takes one (it is then spilled) or
    /// the holder asks for it again. Bound: one per holder and stream.
    released: BTreeSet<(PeerKey, Stream)>,
}

/// A STREAM_REQUEST held while the first wave ramps.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pending {
    pub(crate) peer: PeerKey,
    pub(crate) stream: Stream,
    pub(crate) b: Bin,
    pub(crate) tail: Bin,
    pub(crate) at: Time,
}

impl Allocator {
    fn new(now: Time) -> Allocator {
        let window = Window::new(now);
        Allocator {
            next_check: now,
            measuring_since: Time::NIL,
            meter_since: Time::NIL,
            measured: false,
            budget: 0,
            lowered: false,
            rate: 0.0,
            bound_at: Time::NIL,
            capacity: 0,
            latest_floor: None,
            copies: window.copies,
            streams: usize::MAX,
            window,
            unconstrained: false,
            stats: AllocCounters::default(),
            first_wave: 0,
            first_wave_capacity: 0,
            ramping: false,
            ramped: false,
            over: 0,
            next_step: Time::NIL,
            pending: Vec::new(),
            spilled: BTreeMap::new(),
            released: BTreeSet::new(),
        }
    }

    /// The copies the measured budget pays for, one at least, whoever takes
    /// them; before it is measured those in effect.
    fn paid(&self, streams: usize) -> usize {
        if self.measured {
            Allocator::whole(self.budget, streams)
        } else {
            self.copies
        }
    }

    /// The copies that so many slots pay for, one at least.
    fn whole(slots: usize, streams: usize) -> usize {
        (slots / streams.max(1)).max(1)
    }

    /// Whether a budget that falls to `slots` is lowered to them.
    fn falls(budget: usize, slots: usize) -> bool {
        (slots as f64) < budget as f64 * (1.0 - OVER_BUDGET)
    }

    /// Whether one lowered to `slots` is cut: it pays for fewer whole copies.
    /// The slots past those push nothing, so without them alone everyone is
    /// pushed what they were.
    fn cuts(budget: usize, slots: usize, streams: usize) -> bool {
        Allocator::falls(budget, slots)
            && Allocator::whole(slots, streams) < Allocator::whole(budget, streams)
    }

    /// Another meter reads the capacity from `now` on: until a check measures
    /// the budget by that, a measured one pays for the copies in effect, uncut.
    /// The busy time's meter reads what the runner measured all along, so the
    /// next check does. Another (an uplink meter, the carried meter) starts
    /// `blank`: the checks wait for [`ALLOC_MEASURE`] of it, as the first one
    /// waits for the store rate's. The store rate's own wait isn't begun again.
    fn start_meter(&mut self, blank: bool, streams: usize, now: Time) {
        self.budget = self.budget.min(self.copies.saturating_mul(streams));
        self.lowered = false;
        self.meter_since = if blank { now } else { Time::NIL };
    }

    /// Whether a check at `now` measures the budget.
    fn measures(&self, now: Time) -> bool {
        let waited = |since: Time| now - since >= ALLOC_MEASURE;
        !self.measuring_since.is_nil()
            && waited(self.measuring_since)
            && (self.meter_since.is_nil() || waited(self.meter_since))
    }

    /// Whether the budget, which pays for `paid` copies, is what keeps the
    /// copies in effect from being more: the window's cap is the least of
    /// `paid` and the neighbours, so with as many neighbours as `paid`, or
    /// fewer (or none), one copy more would change nothing. A window that
    /// holds fewer than `paid` doesn't count: the queue a fall of the uplink
    /// leaves halves it under the budget the fall cut, which would forget the
    /// cut while the uplink stays fallen.
    fn binds(paid: usize, neighbours: usize) -> bool {
        paid < neighbours
    }

    /// Fills `out`'s seed fields.
    pub(super) fn push_stats(&self, out: &mut super::PushStats) {
        out.seed_budget = self.budget;
        out.seed_budget_capacity = self.capacity;
        out.seed_latest_floor_ms = self
            .latest_floor
            .map(|d| d.as_millis().max(0).unsigned_abs());
        out.seed_window = self.window.copies;
        out.seed_copies = self.copies;
        out.seed_first_wave = self.first_wave;
        out.seed_first_wave_capacity = self.first_wave_capacity;
    }
}

/// An adaptive seed's cumulative counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocCounters {
    /// Requests accepted, and declined.
    pub accepted: u64,
    pub declined: u64,
    /// Neighbours that became holders, and stopped being holders.
    pub joined: u64,
    pub left: u64,
    /// Holders barred for not announcing their pushes, and because most
    /// of their reporters saw them push nothing.
    pub silenced: u64,
    pub unserved: u64,
    /// What became of the report entries.
    pub reports: ReportCounters,
}

/// What became of report entries: tallied, or counting for nothing and
/// why (see the module docs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReportCounters {
    pub tallied: u64,
    /// The parent isn't a neighbour, or two neighbours share its id.
    pub unknown: u64,
    /// Invalid: the parent is the reporter, the stream is past the count,
    /// or the entry is past [`report_entry_limit`].
    pub invalid: u64,
    /// The reporter takes the stream from the seed.
    pub reporter_fed: u64,
    /// The parent doesn't take the stream from the seed.
    pub subject_unfed: u64,
    /// The reporter doesn't announce the stream.
    pub reporter_silent: u64,
    /// The reporter's first copies of the stream come well before its
    /// parent's hits.
    pub too_early: u64,
    /// More misses than hits, and the reporter's repairs don't come later
    /// than the hits.
    pub misses_unseen: u64,
}

impl ReportCounters {
    fn add(&mut self, o: &ReportCounters) {
        let ReportCounters {
            tallied,
            unknown,
            invalid,
            reporter_fed,
            subject_unfed,
            reporter_silent,
            too_early,
            misses_unseen,
        } = *o;
        for (a, b) in [
            (&mut self.tallied, tallied),
            (&mut self.unknown, unknown),
            (&mut self.invalid, invalid),
            (&mut self.reporter_fed, reporter_fed),
            (&mut self.subject_unfed, subject_unfed),
            (&mut self.reporter_silent, reporter_silent),
            (&mut self.too_early, too_early),
            (&mut self.misses_unseen, misses_unseen),
        ] {
            *a = a.saturating_add(b);
        }
    }
}

/// Why a report entry counts for nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unheard {
    ReporterFed,
    SubjectUnfed,
    ReporterSilent,
    TooEarly,
    MissesUnseen,
}

impl Unheard {
    fn count(self, c: &mut ReportCounters) {
        let n = match self {
            Unheard::ReporterFed => &mut c.reporter_fed,
            Unheard::SubjectUnfed => &mut c.subject_unfed,
            Unheard::ReporterSilent => &mut c.reporter_silent,
            Unheard::TooEarly => &mut c.too_early,
            Unheard::MissesUnseen => &mut c.misses_unseen,
        };
        *n = n.saturating_add(1);
    }
}

/// A seed's view of its neighbours, for diagnostics and tests.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SeedAllocationStats {
    pub neighbours: Vec<SeedNeighbour>,
    /// An adaptive seed's latest check (zero otherwise): the budget in
    /// stream slots (zero until measured), the window and the copies in
    /// effect, and the counters.
    pub budget: usize,
    pub window: usize,
    pub copies: usize,
    pub counters: AllocCounters,
}

/// One neighbour of a seed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeedNeighbour {
    pub peer: PeerKey,
    /// The streams pushed to it.
    pub streams: Vec<Stream>,
    /// Per stream, the mean one-way delay of its first copies over the
    /// last one or two [`REPORT_BUCKET`]s as its reports give them, by its
    /// clock: `None` without any.
    pub lags: Vec<Option<Duration>>,
    /// The channel's round trip, and its smallest link round trip lately.
    pub rtt: Duration,
    pub min_rtt: Option<Duration>,
    /// An adaptive seed's holder.
    pub holder: bool,
    /// Barred from holding a copy.
    pub barred: bool,
    /// At an adaptive seed's latest check: the reporters that voted on it,
    /// whether most saw it serve (`None`: too few to tell), and the median
    /// of their hits' mean one-way delay, each by its reporter's clock;
    /// whether the seed's pushes to it kept up.
    pub reporters: usize,
    pub served: Option<bool>,
    pub report_delay: Option<Duration>,
    pub kept_up: bool,
    /// What became of its own report entries.
    pub reports: ReportCounters,
}

/// An adaptive seed's admission of a request: whether it holds, by which
/// rule, and the numbers the rule compared.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Grant {
    pub(crate) ok: bool,
    pub(crate) rule: AdmitRule,
    pub(crate) holders: usize,
    pub(crate) copies: usize,
    pub(crate) held: usize,
    pub(crate) per_holder: usize,
}

/// A round trip of the link to the channel's peer, at a seed.
pub(crate) fn round_trip(pc: &mut Option<PushChannel>, rtt: Duration, now: Time) {
    if let Some(pc) = pc.as_mut() {
        pc.holder.round_trip(rtt, now);
    }
}

/// The delivery rate of the link to the channel's peer (bytes per second,
/// the driver's path measure), at a seed.
pub(crate) fn delivered(pc: &mut Option<PushChannel>, rate: u64) {
    if let Some(pc) = pc.as_mut() {
        pc.holder.delivered = Some(pc.holder.delivered.map_or(rate, |r| r.min(rate)));
    }
}

/// Report rules 3 and 4 (see the module docs) on a reporter's delays on a
/// stream, all by its clock: its first copies, a subject's hits to it,
/// and the repairs of the subject's misses. `missing`: the entry has more
/// misses than hits.
fn check_delays(
    first: Delays,
    hits: Delays,
    repairs: Delays,
    missing: bool,
) -> Result<(), Unheard> {
    let Some(h) = hits.mean() else {
        return Ok(());
    };
    if first
        .mean()
        .is_some_and(|f| f < h - early_slack(first, hits))
    {
        return Err(Unheard::TooEarly);
    }
    if missing
        && repairs
            .mean()
            .is_some_and(|r| r < h + repair_lead(hits, repairs))
    {
        return Err(Unheard::MissesUnseen);
    }
    Ok(())
}

/// How much sooner than a subject's hits a reporter's first copies may
/// arrive on average (rule 3), in milliseconds.
fn early_slack(_first: Delays, _hits: Delays) -> f64 {
    to_ms(REPORT_JITTER)
}

/// How much later than a subject's hits the repairs of its misses arrive
/// on average at least (rule 4), in milliseconds.
fn repair_lead(_hits: Delays, _repairs: Delays) -> f64 {
    to_ms(DEADLINE_MARGIN)
}

fn to_ms(d: Duration) -> f64 {
    d.as_nanos() as f64 / 1e6
}

fn from_ms(ms: f64) -> Duration {
    Duration::from_nanos((ms * 1e6) as i64)
}

impl PeerSwarmScheduler {
    /// A seed allocating by its own measurements: no pin.
    pub(crate) fn adaptive_seed(&self) -> bool {
        self.s.is_seed
            && self.s.seed.allocation != SeedAllocation::Admission
            && self.s.push.as_ref().is_some_and(|p| p.pin.is_none())
    }

    /// Another meter reads the node's capacity from `now` on, `blank` so far.
    pub(crate) fn start_meter(&mut self, blank: CapacityReading, now: Time) {
        let streams = usize::from(self.s.stream_count.max(1));
        let early = self.s.early_stream_rate(now);
        let Some(p) = self.s.push.as_mut() else {
            return;
        };
        p.upload.reading = blank;
        let Some(a) = p.alloc.as_mut() else {
            return;
        };
        let was = a.budget;
        a.start_meter(p.upload.starts_blank(), streams, now);
        if a.budget != was {
            let upload = p.upload.for_budget();
            self.s.tap.emit(self.s.key, None, || {
                budget_event(a, BudgetCause::Meter, &upload, None, early)
            });
        }
    }

    /// What an adaptive seed's budget says of itself; `None` of any other
    /// swarm.
    #[cfg(test)]
    pub(crate) fn seed_load(&mut self, now: Time) -> Option<SeedLoad> {
        self.meter_facts(now, false)?.seed_load()
    }

    /// A hybrid swarm's facts for the meter log and the uplink meter
    /// ([`crate::meter_log`]); `None` of any other. All it moves is the stream
    /// rate's window, to `now`. Without `streams_too` the per-stream lists,
    /// which no meter takes, are left empty, and it allocates nothing.
    pub(crate) fn meter_facts(&mut self, now: Time, streams_too: bool) -> Option<SwarmFacts> {
        if !self.s.hybrid() {
            return None;
        }
        let rate = self.s.stream_rate(now);
        let early_rate = self.s.early_stream_rate(now);
        let cost = self.s.stream_cost().unwrap_or(0.0);
        let neighbours = self
            .channels
            .values()
            .filter(|c| c.handshake_received)
            .count();
        let p = self.s.push.as_ref()?;
        let first = p.first_stored;
        let streams = usize::from(self.s.stream_count);
        let budget = p.alloc.as_ref().map(|a| {
            let paid = a.paid(streams);
            BudgetFacts {
                measured: a.measured,
                slots: a.budget,
                paid,
                copies: a.copies,
                window: a.window.copies,
                cut: a.lowered,
                window_cut: a.window.ssthresh != usize::MAX,
                rate: a.rate,
                binds: Allocator::binds(paid, neighbours),
            }
        });
        Some(SwarmFacts {
            swarm: self.s.key,
            seed: self.s.is_seed,
            allocation: self.s.seed.allocation,
            pinned: p.pin.is_some(),
            streams: self.s.stream_count,
            stream_rate: rate,
            early_rate,
            elapsed: if first.is_nil() {
                Duration::ZERO
            } else {
                (now - first).max(Duration::ZERO)
            },
            neighbours,
            budget,
            children: self
                .s
                .streams
                .iter()
                .filter(|_| streams_too)
                .map(|st| st.subscribers.len())
                .collect(),
            interior: p.interior.filter(|_| !self.s.is_seed),
            parents: p
                .subs
                .iter()
                .filter(|_| streams_too)
                .map(|x| x.open.map(|o| o.peer))
                .collect(),
            committed: self.s.children() as f64 * cost,
        })
    }

    /// Whether `peer`'s request for `stream` waits for the first wave's
    /// ramp rather than being declined now: the ramp's copies are taken
    /// and `peer` holds none. It is then held.
    pub(crate) fn defer_request(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        b: Bin,
        tail: Bin,
        now: Time,
    ) -> bool {
        if !self.adaptive_seed() {
            return false;
        }
        let holders = self.holders();
        let free = self
            .channels
            .get(&peer)
            .and_then(|c| c.push.as_ref())
            .is_some_and(|pc| !pc.holder.holds && !pc.holder.barred(now));
        let Some(a) = self.s.push.as_mut().and_then(|p| p.alloc.as_mut()) else {
            return false;
        };
        if !a.ramping || !free || a.unconstrained || holders < a.copies {
            return false;
        }
        if !a
            .pending
            .iter()
            .any(|x| x.peer == peer && x.stream == stream)
        {
            a.pending.push(Pending {
                peer,
                stream,
                b,
                tail,
                at: now,
            });
        }
        self.s
            .seed_decide(now, Some(peer), |_| SeedDecisionKind::Deferred { stream });
        true
    }

    /// The first wave's ramp: while the uplink keeps up, double the copies
    /// every [`RAMP_STEP`]; it ends at the first sign it doesn't, once the
    /// budget is measured, or with a copy for every neighbour.
    pub(crate) fn ramp_first_wave(&mut self, now: Time) {
        let neighbours = self
            .channels
            .values()
            .filter(|c| c.handshake_received)
            .count();
        let carried = self.holders_subscribed();
        let early = self.s.early_stream_rate(now);
        let streams = usize::from(self.s.stream_count.max(1));
        let holders = self.holders();
        let alloc = self.s.targets.alloc;
        let Some(p) = self.s.push.as_mut() else {
            return;
        };
        let upload = p.upload;
        let Some(a) = p.alloc.as_mut() else {
            return;
        };
        if !a.ramping || now < a.next_step {
            return;
        }
        a.next_step = now + RAMP_STEP;
        let delay = upload.latest_delay.unwrap_or(Duration::ZERO);
        // A queue below the runner for two steps in a row shows the ramp
        // overshot where the busy time can't see (one alone may be a
        // retransmission's delay, which holds it): it ends at the copies the
        // links delivered, between half and one fewer, and past it the
        // window grows a copy at a time.
        if delay >= RAMP_QUEUE {
            a.over = a.over.saturating_add(1);
            if a.over < RAMP_OVER {
                return;
            }
            a.ramping = false;
            let carried = match early {
                Some(rate) if rate > 0.0 => {
                    ((upload.delivered - upload.others).max(0.0) / rate) as usize / streams
                }
                _ => 0,
            };
            let copies = (a.window.copies / 2)
                .max(carried.min(a.window.copies.saturating_sub(1)))
                .max(FIRST_WAVE_UNKNOWN);
            a.window.copies = copies;
            a.window.ssthresh = copies;
            a.window.since = now;
            a.window.probe_at = now + WINDOW_PROBE;
            a.copies = copies;
            let row = window_row(a, WindowPhase::RampEnd, holders, Signals::default());
            let key = self.s.key;
            self.s.tap.emit(key, None, || {
                budget_event(a, BudgetCause::RampEnd, &upload.for_budget(), None, early)
            });
            self.s
                .seed_decide(now, None, |_| SeedDecisionKind::Window(row));
            return;
        }
        a.over = 0;
        // Measured, or a copy at every neighbour: the window takes over.
        if a.measured || a.window.copies >= neighbours {
            a.ramping = false;
            return;
        }
        // Pushes waiting in the runner are load the busy time sees: hold
        // until they clear. Answers waiting don't count: they yield to
        // pushes, and waiting viewers pull while the ramp holds them.
        if upload.push_busy_recent >= RAMP_BUSY {
            return;
        }
        // It grows only while every copy is carried, as a congestion
        // window only while it limits what's sent (RFC 7661): a copy with
        // no subscription (free, or given to a neighbour still backing off
        // a decline) carries no load for the queue or the busy time to
        // read, and those neighbours may all ask later, at once.
        if carried < a.window.copies {
            return;
        }
        // The busy-time reading over-reads while buffers below the runner
        // hide a load, and never under-reads one it saw: the copies it pays
        // for bound the ramp, or those that an uplink meter's does once it
        // shows the uplink.
        let paid = match (upload.for_budget().capacity(), early) {
            (Some(cap), Some(rate)) => {
                ((cap * alloc - upload.others).max(0.0) / rate) as usize / streams
            }
            _ => usize::MAX,
        };
        let copies = if delay < RAMP_QUEUE / 2 {
            a.window.copies.saturating_mul(2)
        } else {
            a.window.copies.saturating_add(1)
        }
        .min(neighbours)
        .min(paid.max(FIRST_WAVE_UNKNOWN));
        if copies <= a.window.copies {
            return;
        }
        a.window.copies = copies;
        a.window.since = now;
        a.copies = copies;
        a.first_wave = a.first_wave.max(copies);
        let row = window_row(a, WindowPhase::Ramp, holders, Signals::default());
        let key = self.s.key;
        self.s.tap.emit(key, None, || {
            budget_event(a, BudgetCause::Ramp, &upload.for_budget(), None, early)
        });
        self.s
            .seed_decide(now, None, |_| SeedDecisionKind::Window(row));
    }

    /// The held requests to answer now: all once the ramp ended, those
    /// past [`PENDING_MAX`], and, oldest first, as many as the copies cover.
    pub(crate) fn due_requests(&mut self, now: Time) -> Vec<Pending> {
        let holders = self.holders();
        let Some(a) = self.s.push.as_mut().and_then(|p| p.alloc.as_mut()) else {
            return Vec::new();
        };
        if a.pending.is_empty() {
            return Vec::new();
        }
        if !a.ramping {
            return std::mem::take(&mut a.pending);
        }
        let mut room = a.copies.saturating_sub(holders);
        let mut due = Vec::new();
        let mut seen: Vec<PeerKey> = Vec::new();
        a.pending.retain(|x| {
            let new_holder = !seen.contains(&x.peer);
            if now - x.at >= PENDING_MAX || !new_holder || room > 0 {
                if new_holder && now - x.at < PENDING_MAX {
                    room -= 1;
                    seen.push(x.peer);
                }
                due.push(*x);
                false
            } else {
                true
            }
        });
        due
    }

    /// Whether `peer`, which holds `held` of our streams, takes `stream`
    /// where it spilled from a holder: it is not that holder, and holds no
    /// more of our streams than any other neighbour with room that asked
    /// within [`HOLDER_GRACE`]. It then holds it as a satellite.
    fn take_spilled(&mut self, peer: PeerKey, stream: Stream, held: usize, now: Time) -> bool {
        let Some(from) = self
            .s
            .push
            .as_ref()
            .and_then(|p| p.alloc.as_ref())
            .and_then(|a| {
                a.spilled
                    .iter()
                    .find(|&(&(h, s), to)| s == stream && h != peer && to.is_none())
                    .map(|(&(h, _), _)| h)
            })
            .or_else(|| self.released_from(peer, stream, now))
        else {
            return false;
        };
        let mut counts: BTreeMap<PeerKey, usize> = BTreeMap::new();
        for st in &self.s.streams {
            for x in &st.subscribers {
                *counts.entry(x.channel).or_default() += 1;
            }
        }
        let fewest = self
            .channels
            .iter()
            .filter(|(p, c)| **p != from && c.handshake_received)
            .filter_map(|(p, c)| c.push.as_ref().map(|pc| (p, &pc.holder)))
            .filter(|(p, h)| {
                let n = counts.get(*p).copied().unwrap_or(0);
                !h.barred(now) && now - h.active <= HOLDER_GRACE && h.room(n)
            })
            .map(|(p, _)| counts.get(p).copied().unwrap_or(0))
            .min();
        if fewest.is_some_and(|f| held > f) {
            return false;
        }
        let mut joined = None;
        if let Some(h) = self
            .channels
            .get_mut(&peer)
            .and_then(|c| c.push.as_mut())
            .map(|pc| &mut pc.holder)
            && !h.holds
        {
            h.join(now);
            h.satellite = true;
            joined = Some(h.min_rtt(now));
            let key = self.s.key;
            self.s.tap.emit(key, Some(peer), || TapKind::HolderJoined {
                satellite: true,
            });
        }
        if let Some(a) = self.s.push.as_mut().and_then(|p| p.alloc.as_mut()) {
            a.released.remove(&(from, stream));
            a.spilled.insert((from, stream), Some(peer));
            a.stats.accepted = a.stats.accepted.saturating_add(1);
        }
        if let Some(rtt) = joined {
            self.seed_joined(peer, true, rtt, now);
        }
        true
    }

    /// `peer` cancelled its subscription to `stream`. A holder's own
    /// cancel of a stream of its copy releases the stream: while no one
    /// else takes it from us, the next near neighbour to ask holds it as a
    /// satellite, so the copy stays whole while the holder backs off it.
    /// True if it did.
    pub(crate) fn holder_released(&mut self, peer: PeerKey, stream: Stream) -> bool {
        if !self.adaptive_seed() {
            return false;
        }
        let primary = self
            .channels
            .get(&peer)
            .and_then(|c| c.push.as_ref())
            .is_some_and(|pc| pc.holder.primary());
        if !primary {
            return false;
        }
        let held = self
            .s
            .streams
            .iter()
            .filter(|st| st.subscribers.iter().any(|x| x.channel == peer))
            .count();
        let Some(a) = self.s.push.as_mut().and_then(|p| p.alloc.as_mut()) else {
            return false;
        };
        let out = a.spilled.keys().filter(|&&(h, _)| h == peer).count()
            + a.released.iter().filter(|&&(h, _)| h == peer).count();
        if !a.unconstrained && held + out < a.streams {
            a.released.insert((peer, stream));
            return true;
        }
        false
    }

    /// The holder whose released `stream` `peer` may take: the stream has
    /// no subscriber, and `peer` is no farther than the farthest holder.
    fn released_from(&self, peer: PeerKey, stream: Stream, now: Time) -> Option<PeerKey> {
        let a = self.s.push.as_ref().and_then(|p| p.alloc.as_ref())?;
        let from = a
            .released
            .iter()
            .find(|&&(h, s)| s == stream && h != peer)
            .map(|&(h, _)| h)?;
        let uncovered = self
            .s
            .streams
            .get(usize::from(stream))
            .is_some_and(|st| st.subscribers.is_empty());
        let rtt = |p: &PeerKey| {
            self.channels
                .get(p)
                .and_then(|c| c.push.as_ref())
                .and_then(|pc| pc.holder.min_rtt(now))
        };
        let farthest = self
            .channels
            .iter()
            .filter(|(_, c)| c.push.as_ref().is_some_and(|pc| pc.holder.primary()))
            .filter_map(|(p, _)| rtt(p))
            .max();
        let near = rtt(&peer)
            .zip(farthest)
            .is_some_and(|(r, f)| r <= f + NEAR_MARGIN.max(f / 10));
        (uncovered && near).then_some(from)
    }

    /// An adaptive seed's admission of `peer`'s new request for `stream`.
    pub(crate) fn grant(&mut self, peer: PeerKey, stream: Stream, now: Time) -> Grant {
        let holders = self.holders();
        let held = self
            .s
            .streams
            .iter()
            .filter(|st| st.subscribers.iter().any(|x| x.channel == peer))
            .count();
        let Some((holds, barred, room)) = self
            .channels
            .get_mut(&peer)
            .and_then(|c| c.push.as_mut())
            .map(|pc| {
                pc.holder.active = now;
                (
                    pc.holder.primary(),
                    pc.holder.barred(now),
                    pc.holder.room(held),
                )
            })
        else {
            return Grant {
                rule: AdmitRule::SeedNoCopy,
                ..Grant::default()
            };
        };
        if !barred && room && self.take_spilled(peer, stream, held, now) {
            let copies = self
                .s
                .push
                .as_ref()
                .and_then(|p| p.alloc.as_ref())
                .map_or(0, |a| a.copies);
            return Grant {
                ok: true,
                rule: AdmitRule::SeedHolder,
                holders,
                copies,
                held,
                per_holder: held + 1,
            };
        }
        let early = self.s.early_stream_rate(now);
        let streams = usize::from(self.s.stream_count.max(1));
        let neighbours = self
            .channels
            .values()
            .filter(|c| c.handshake_received)
            .count();
        let alloc = self.s.targets.alloc;
        let Some(p) = self.s.push.as_mut() else {
            return Grant {
                rule: AdmitRule::SeedNoCopy,
                ..Grant::default()
            };
        };
        let budget = p.upload.for_budget();
        let cap = budget.capacity();
        let a = p.alloc.get_or_insert_with(|| Allocator::new(now));
        let seed_log = &mut self.s.seed_log;
        // The first wave's size, from the early measurements.
        if !a.measured
            && !a.ramped
            && a.window.ssthresh == usize::MAX
            && let (Some(cap), Some(rate)) = (cap, early)
        {
            let paid = ((cap * alloc - p.upload.others).max(0.0) / rate) as usize / streams;
            // Without a known capacity, and until the reading shows the
            // uplink, the wave ramps.
            let unknown = budget.hint.is_none() && !budget.shown();
            if unknown && !a.ramping && a.first_wave == 0 {
                a.ramping = true;
                a.ramped = true;
                a.next_step = now + RAMP_STEP;
            }
            let w = paid
                .min(neighbours)
                .min(if a.ramping {
                    FIRST_WAVE_UNKNOWN
                } else if unknown && budget.by_uplink() {
                    // A reading that no longer shows the uplink.
                    0
                } else {
                    usize::MAX
                })
                .max(a.window.copies);
            if w > a.window.copies {
                a.window.copies = w;
                a.window.since = now;
                a.copies = w;
                a.first_wave = w;
                a.first_wave_capacity = cap as u64;
                if let Some(l) = seed_log.as_mut() {
                    let row = window_row(a, WindowPhase::FirstWave, holders, Signals::default());
                    l.decide(now, None, SeedDecisionKind::Window(row));
                }
                let others = p.upload.others;
                self.s
                    .tap
                    .emit(self.s.key, None, || TapKind::SeedFirstWave {
                        capacity: cap as u64,
                        early_rate: rate as u64,
                        others: others as u64,
                        neighbours: neighbours as u64,
                        copies: w as u64,
                    });
            }
        }
        let holder = !barred && (holds || a.unconstrained || holders < a.copies);
        if holder
            && !holds
            && let Some(h) = self
                .channels
                .get_mut(&peer)
                .and_then(|c| c.push.as_mut())
                .map(|pc| &mut pc.holder)
        {
            h.join(now);
            let rtt = h.min_rtt(now);
            let key = self.s.key;
            self.s.tap.emit(key, Some(peer), || TapKind::HolderJoined {
                satellite: false,
            });
            if let Some(a) = self.s.push.as_mut().and_then(|p| p.alloc.as_mut()) {
                a.stats.joined = a.stats.joined.saturating_add(1);
            }
            self.adopt(peer, now);
            self.seed_joined(peer, false, rtt, now);
        }
        let Some(a) = self.s.push.as_mut().and_then(|p| p.alloc.as_mut()) else {
            return Grant {
                rule: AdmitRule::SeedNoCopy,
                ..Grant::default()
            };
        };
        let ok = holder && held < a.streams && room;
        let n = if ok {
            &mut a.stats.accepted
        } else {
            &mut a.stats.declined
        };
        *n = n.saturating_add(1);
        let rule = if ok {
            AdmitRule::SeedHolder
        } else if barred {
            AdmitRule::SeedBarred
        } else if !holder {
            AdmitRule::SeedNoCopy
        } else {
            AdmitRule::SeedStreamsHeld
        };
        Grant {
            ok,
            rule,
            holders,
            copies: a.copies,
            held,
            per_holder: a.streams,
        }
    }

    /// An adaptive seed's push of `bin` to `peer`, queued at `queued`, met
    /// `fate` at `now`. A cancelled push's wait counts as a written one's:
    /// it waited in our queue all the same, though the peer never got it.
    pub(crate) fn note_push(
        &mut self,
        peer: PeerKey,
        bin: Bin,
        queued: Time,
        fate: PushFate,
        now: Time,
    ) {
        let Some(since) = self
            .s
            .push
            .as_ref()
            .and_then(|p| p.alloc.as_ref())
            .map(|a| a.window.since)
        else {
            return;
        };
        let Some(h) = self
            .channels
            .get_mut(&peer)
            .and_then(|c| c.push.as_mut())
            .map(|pc| &mut pc.holder)
        else {
            return;
        };
        if fate == PushFate::Written && h.sample.is_none() {
            h.sample = Some((bin, now));
        }
        let stale = fate == PushFate::Stale;
        if stale {
            h.starved = true;
        } else {
            let w = now - queued;
            h.fed = Some(h.fed.map_or(w, |x| x.min(w)));
        }
        if queued < since {
            return;
        }
        if stale {
            h.stale = true;
        } else {
            let w = now - queued;
            h.wait = Some(h.wait.map_or(w, |x| x.min(w)));
        }
    }

    /// An adaptive seed subscribed `peer` to `stream`, a take if it
    /// wasn't subscribed (`taken`): where its pushes started ([`Tenure`]).
    pub(crate) fn seed_subscribed(&mut self, peer: PeerKey, stream: Stream, taken: bool) {
        if !self.adaptive_seed() {
            return;
        }
        let streams = usize::from(self.s.stream_count);
        let Some(b) = self
            .s
            .streams
            .get(usize::from(stream))
            .and_then(|st| st.subscribers.iter().find(|x| x.channel == peer))
            .map(|x| x.start_bin.base_left())
        else {
            return;
        };
        if let Some(pc) = self.channels.get_mut(&peer).and_then(|c| c.push.as_mut()) {
            pc.tenure.subscribed(streams, stream, b, taken);
        }
    }

    /// The window's signals since the last check; they start over.
    fn window_signals(&mut self, saturated: bool) -> Signals {
        let in_use: BTreeSet<PeerKey> = self
            .s
            .streams
            .iter()
            .flat_map(|st| st.subscribers.iter().map(|x| x.channel))
            .collect();
        let mut s = Signals {
            saturated,
            ..Signals::default()
        };
        for (peer, c) in &mut self.channels {
            let Some(h) = c.push.as_mut().map(|pc| &mut pc.holder) else {
                continue;
            };
            let (wait, stale) = (h.wait.take(), std::mem::take(&mut h.stale));
            let (fed, starved) = (h.fed.take(), std::mem::take(&mut h.starved));
            if let Some(l) = self.s.seed_log.as_mut() {
                let r = l.check_of(*peer);
                r.wait = fed;
                r.stale = starved;
            }
            h.entries = 0;
            h.items = 0;
            if !h.holds {
                h.kept = 0;
                continue;
            }
            let kept = !starved && fed.is_some_and(|w| w <= PUSH_WAIT_OVERLOAD);
            h.kept = (h.kept << 1) | u8::from(kept);
            if in_use.contains(peer) && !h.satellite {
                s.in_use += 1;
            }
            if wait.is_some() || stale {
                s.pushed += 1;
                if stale || wait.is_some_and(|w| w > PUSH_WAIT_TARGET) {
                    s.behind += 1;
                }
                if stale || wait.is_some_and(|w| w > PUSH_WAIT_OVERLOAD) {
                    s.overloaded += 1;
                }
            }
        }
        s
    }

    /// The neighbours holding a copy and subscribed to a stream of it.
    fn holders_subscribed(&self) -> usize {
        self.channels
            .iter()
            .filter(|(peer, c)| {
                c.push.as_ref().is_some_and(|pc| pc.holder.primary())
                    && self
                        .s
                        .streams
                        .iter()
                        .any(|st| st.subscribers.iter().any(|x| x.channel == **peer))
            })
            .count()
    }

    /// The neighbours holding a copy.
    fn holders(&self) -> usize {
        self.channels
            .values()
            .filter(|c| c.push.as_ref().is_some_and(|pc| pc.holder.primary()))
            .count()
    }

    /// An adaptive seed's check: the budget and the window, then the
    /// holders.
    pub(crate) fn check_allocation(&mut self, now: Time, q: &mut impl PeerTaskQueue) {
        if !self.adaptive_seed() {
            return;
        }
        let rate = self.s.stream_rate(now);
        let streams = usize::from(self.s.stream_count);
        let neighbours = self
            .channels
            .values()
            .filter(|c| c.handshake_received)
            .count();
        let holders = self.holders();
        let targets = self.s.targets;
        let Some(p) = self.s.push.as_mut() else {
            return;
        };
        let upload = p.upload;
        let a = p.alloc.get_or_insert_with(|| Allocator::new(now));
        if now < a.next_check {
            return;
        }
        a.next_check = now + ALLOC_CHECK_INTERVAL;
        if let Some(l) = self.s.seed_log.as_mut() {
            l.check_begin();
        }
        let signals = self.window_signals(upload.busy >= targets.shed);
        let upload = upload.for_budget();
        let early = self.s.early_stream_rate(now);
        let follows = self.s.seed.qos == SeedQos::ByAllocation;
        let Some(a) = self.s.push.as_mut().and_then(|p| p.alloc.as_mut()) else {
            return;
        };
        // For the tap: what the check changes, its measurement's budget
        // included.
        let was = (a.budget, a.copies, a.streams);

        if rate > 0.0 && a.measuring_since.is_nil() {
            a.measuring_since = now;
        }
        let measuring = a.measures(now);
        let cut = a.window.ssthresh != usize::MAX;
        if let Some(cap) = upload
            .seed_capacity(cut)
            .filter(|_| measuring && rate > 0.0)
        {
            let pays = |rate: f64| {
                (((cap * targets.alloc - upload.others).max(0.0) / rate) as usize).max(streams)
            };
            let target = pays(rate);
            if !a.measured || target > a.budget || Allocator::falls(a.budget, target) {
                a.lowered |= [target, pays(a.rate)]
                    .into_iter()
                    .all(|slots| Allocator::cuts(a.budget, slots, streams));
                (a.budget, a.rate) = (target, rate);
            }
            a.measured = true;
            a.capacity = cap as u64;
            a.latest_floor = upload.latest_floor();
        }
        let before = (a.budget, a.copies, a.streams);
        let paid = if a.measured {
            a.paid(streams)
        } else if !follows && upload.by_uplink() && !upload.shown() {
            // Neither a reading nor the pushes' waits say what more cost.
            a.window.copies
        } else if let (Some(cap), Some(rate)) = (upload.capacity(), early) {
            (((cap * targets.alloc - upload.others).max(0.0) / rate) as usize / streams.max(1))
                .max(a.window.copies)
        } else {
            usize::MAX
        };
        let cap = paid.min(neighbours);
        let changed = if follows {
            a.window.update(signals, cap, now)
        } else {
            a.window.track(cap, now)
        };
        a.copies = a.window.copies;
        if Allocator::binds(paid, neighbours) {
            a.bound_at = now;
        }
        a.lowered &= now - a.bound_at < CUT_UNBOUND;
        if a.measured {
            a.streams = streams;
        }
        a.unconstrained =
            a.measured && a.budget >= neighbours.saturating_mul(streams) && a.copies >= neighbours;
        let copies = a.copies;
        let key = self.s.key;
        if changed || signals.pushed > 0 {
            self.s.tap.emit(key, None, || TapKind::SeedWindow {
                copies: copies as u64,
                pushed: signals.pushed as u64,
                behind: signals.behind as u64,
            });
        }
        let after = (a.budget, a.copies, a.streams);
        if before != after || was != after {
            self.s.tap.emit(key, None, || {
                budget_event(a, BudgetCause::Check, &upload, Some(rate), early)
            });
        }
        if let Some(l) = self.s.seed_log.as_mut() {
            let row = window_row(a, WindowPhase::Check, holders, signals);
            l.decide(now, None, SeedDecisionKind::Window(row));
        }
        if a.unconstrained {
            return;
        }

        // A cut shows the uplink full, as a queue standing below the runner
        // does.
        let cut = self
            .s
            .push
            .as_ref()
            .and_then(|p| p.alloc.as_ref())
            .is_some_and(|a| a.copies < before.1);
        self.spill(upload.queue_stands() || cut, now, q);

        // A holder announces what it is pushed: the first push written to
        // it in an interval is due announced at the check after next.
        // With the seed log on, the streams each neighbour holds.
        let stream_bits = self.s.stream_bits;
        let mut subs: BTreeMap<PeerKey, usize> = BTreeMap::new();
        if self.s.seed_log.is_some() {
            for st in &self.s.streams {
                for x in &st.subscribers {
                    *subs.entry(x.channel).or_default() += 1;
                }
            }
        }
        let mut silent: Vec<PeerKey> = Vec::new();
        for (&peer, c) in &mut self.channels {
            let have = &c.peer_have_bins;
            let Some(h) = c.push.as_mut().map(|pc| &mut pc.holder) else {
                continue;
            };
            let due = std::mem::replace(&mut h.due, h.sample.take());
            if !h.holds {
                h.silent = 0;
                continue;
            }
            let mut judged = false;
            if let Some((bin, at)) = due
                && now - at >= ANNOUNCE_TIMEOUT
            {
                judged = true;
                h.silent = if have.filled_at(bin.base_left()) {
                    0
                } else {
                    h.silent.saturating_add(1)
                };
            }
            if let Some(l) = self.s.seed_log.as_mut() {
                let r = l.check_of(peer);
                r.satellite = h.satellite;
                r.streams = subs.get(&peer).copied().unwrap_or(0);
                r.due = due;
                r.stream = due.map(|(bin, _)| ((bin.base_left().0 >> 1) & stream_bits) as Stream);
                r.judged = judged;
                r.silent = h.silent;
                r.rtt = h.min_rtt(now);
                l.checked(peer, now);
            }
            if h.silent >= SILENT_CHECKS {
                h.bar(now);
                silent.push(peer);
            }
        }
        for &peer in &silent {
            let key = self.s.key;
            self.s.tap.emit(key, Some(peer), || TapKind::HolderSilent);
            let reporters = self
                .channels
                .get(&peer)
                .and_then(|c| c.push.as_ref())
                .map_or(0, |pc| usize::from(pc.holder.reporters));
            self.seed_barred(peer, SeedBar::Silent, reporters, now);
            self.leave(peer, HolderLeft::Silent, now, q);
        }
        let unserved = self.judge(now, q);

        // Holders by the reporters that saw them relay, then round trip
        // (unmeasured ones last), after those whose streams spilled (their
        // copies stay spread). One without a subscription is pending: it
        // keeps its copy for HOLDER_GRACE after it joined or last asked.
        // Past the copies the last ranked subscribed holders go; free copies
        // go to the nearest neighbours that asked within the grace; and with
        // none free, the first ranked of those, if it ranks ahead of the last
        // holder kept (`moves_in`), is given one that holder gives up once
        // it subscribed.
        let subscribed: BTreeSet<PeerKey> = self
            .s
            .streams
            .iter()
            .flat_map(|st| st.subscribers.iter().map(|x| x.channel))
            .collect();
        // Not spilled, reporters that saw it relay, unmeasured, round trip.
        type Rank = (bool, std::cmp::Reverse<u8>, bool, Option<Duration>, PeerKey);
        let mut held: Vec<Rank> = Vec::new();
        let mut askers: Vec<(Duration, std::cmp::Reverse<u8>, PeerKey)> = Vec::new();
        let mut leave: Vec<(PeerKey, HolderLeft)> = Vec::new();
        let mut pending = 0;
        for (&peer, c) in &self.channels {
            let Some(h) = c.push.as_ref().map(|pc| pc.holder) else {
                continue;
            };
            let recent = now - h.active <= HOLDER_GRACE;
            let rtt = h.min_rtt(now);
            // What the reports show it relaying ranks it first.
            let relays = if h.served == Some(true) {
                h.reporters
            } else {
                0
            };
            if h.satellite {
                // A satellite takes no copy: it goes once it holds nothing.
                if h.holds && !subscribed.contains(&peer) && !recent {
                    leave.push((peer, HolderLeft::Idle));
                }
                continue;
            }
            if !h.holds {
                if recent
                    && c.handshake_received
                    && !h.barred(now)
                    && let Some(r) = rtt
                {
                    askers.push((r, std::cmp::Reverse(relays), peer));
                }
            } else if subscribed.contains(&peer) {
                held.push((
                    h.cap.is_none(),
                    std::cmp::Reverse(relays),
                    rtt.is_none(),
                    rtt,
                    peer,
                ));
            } else if recent {
                pending += 1;
            } else {
                leave.push((peer, HolderLeft::Idle));
            }
        }
        held.sort();
        askers.sort();
        leave.extend(
            held.iter()
                .skip(copies)
                .map(|h| (h.4, HolderLeft::PastCopies)),
        );
        let kept = held.len().min(copies);
        let free = copies.saturating_sub(kept + pending);
        let mut join: Vec<PeerKey> = askers.iter().take(free).map(|a| a.2).collect();
        let farthest = kept.checked_sub(1).and_then(|i| held.get(i));
        // A holder whose streams spilled keeps its place: its copy is spread
        // over its satellites, and its link's queue reads as distance.
        let spilled = |p: PeerKey| {
            self.channels
                .get(&p)
                .and_then(|c| c.push.as_ref())
                .is_some_and(|pc| pc.holder.cap.is_some())
        };
        let first = askers.iter().min_by_key(|a| (a.1, a.0, a.2));
        if free == 0
            && pending == 0
            && let (Some(&(r, relays, peer)), Some(&(_, kept_relays, _, far, holder))) =
                (first, farthest)
            && !spilled(holder)
            && moves_in(relays.0, r, kept_relays.0, far)
        {
            join.push(peer);
        }
        for &(peer, why) in &leave {
            self.leave(peer, why, now, q);
        }
        for &peer in &join {
            let mut rtt = None;
            if let Some(h) = self
                .channels
                .get_mut(&peer)
                .and_then(|c| c.push.as_mut())
                .map(|pc| &mut pc.holder)
            {
                h.join(now);
                rtt = h.min_rtt(now);
            }
            let key = self.s.key;
            self.s.tap.emit(key, Some(peer), || TapKind::HolderJoined {
                satellite: false,
            });
            self.adopt(peer, now);
            self.seed_joined(peer, false, rtt, now);
        }
        if let Some(a) = self.s.push.as_mut().and_then(|p| p.alloc.as_mut()) {
            let left = leave.len() + silent.len() + unserved;
            a.stats.left = a.stats.left.saturating_add(left as u64);
            a.stats.joined = a.stats.joined.saturating_add(join.len() as u64);
            a.stats.silenced = a.stats.silenced.saturating_add(silent.len() as u64);
            a.stats.unserved = a.stats.unserved.saturating_add(unserved as u64);
        }
    }

    /// `peer` joined as a holder: it takes over the copy whose holder left
    /// while its satellites kept their streams, and holds what they don't.
    fn adopt(&mut self, peer: PeerKey, now: Time) {
        let gone: Vec<PeerKey> = {
            let Some(a) = self.s.push.as_ref().and_then(|p| p.alloc.as_ref()) else {
                return;
            };
            let mut v: Vec<PeerKey> = a
                .spilled
                .keys()
                .map(|&(h, _)| h)
                .filter(|h| {
                    *h != peer
                        && !self
                            .channels
                            .get(h)
                            .and_then(|c| c.push.as_ref())
                            .is_some_and(|pc| pc.holder.primary())
                })
                .collect();
            v.dedup();
            v
        };
        let Some(&from) = gone.first() else {
            return;
        };
        let Some(a) = self.s.push.as_mut().and_then(|p| p.alloc.as_mut()) else {
            return;
        };
        let taken: Vec<(Stream, Option<PeerKey>)> = a
            .spilled
            .iter()
            .filter(|&(&(h, _), _)| h == from)
            .map(|(&(_, s), &t)| (s, t))
            .collect();
        for &(s, t) in &taken {
            a.spilled.remove(&(from, s));
            a.spilled.insert((peer, s), t);
        }
        let copy = a.streams;
        let cap = copy.saturating_sub(taken.len()).max(1);
        if let Some(h) = self
            .channels
            .get_mut(&peer)
            .and_then(|c| c.push.as_mut())
            .map(|pc| &mut pc.holder)
        {
            h.cap = Some(h.cap.map_or(cap, |c| c.min(cap)));
            h.behind_at = now;
        }
    }

    /// Reads each holder's link and moves streams off those whose links
    /// fall behind (see the module docs), make-before-break.
    fn spill(&mut self, saturated: bool, now: Time, q: &mut impl PeerTaskQueue) {
        let holders = self.holders();
        let Some(a) = self.s.push.as_ref().and_then(|p| p.alloc.as_ref()) else {
            return;
        };
        let copy = a.streams;
        let free = holders < a.copies;
        // Only a single copy spills: see the module docs.
        let steady = !a.ramping && a.copies <= 1;
        let mut held: BTreeMap<PeerKey, Vec<Stream>> = BTreeMap::new();
        for (i, st) in self.s.streams.iter().enumerate() {
            for x in &st.subscribers {
                held.entry(x.channel).or_default().push(i as Stream);
            }
        }
        let streams = usize::from(self.s.stream_count.max(1));
        // A stream's data rate, without what pushes add.
        let data = self.s.stream_rate(now) / PUSH_OVERHEAD;
        let mut spill: Vec<(PeerKey, Stream)> = Vec::new();
        for (&peer, c) in &mut self.channels {
            let Some(h) = c.push.as_mut().map(|pc| &mut pc.holder) else {
                continue;
            };
            let queue = h.take_queue(now);
            let delivered = h.delivered.take();
            if let Some(l) = self.s.seed_log.as_mut() {
                let r = l.check_of(peer);
                r.queue = queue;
                r.delivered = delivered;
            }
            let mine = held.get(&peer).map_or(&[][..], Vec::as_slice);
            if !h.holds || mine.is_empty() {
                h.behind = 0;
                continue;
            }
            // A link whose delivery rate kept up with its streams' data rate
            // since the last check carries them: a queue its round trip
            // reads is latency (its acknowledgements wait behind the
            // holder's own relaying), not a link too slow.
            let carries = delivered.is_some_and(|d| d as f64 >= mine.len() as f64 * data);
            if queue.is_some_and(|d| d >= SPILL_QUEUE) && !carries {
                h.behind_at = now;
                // Behind counts only where it would spill: a single copy
                // on an uplink with room.
                h.behind = if saturated || !steady {
                    0
                } else {
                    h.behind.saturating_add(1)
                };
            } else {
                h.behind = 0;
                if let Some(cap) = h.cap
                    && now - h.behind_at >= SPILL_HOLD
                {
                    h.cap = (cap + 1 < streams).then_some(cap + 1);
                    h.behind_at = now;
                }
            }
            if h.behind >= SPILL_CHECKS && steady {
                // Still behind at the next check, it spills again. A
                // satellite takes no more, and keeps what it holds.
                h.behind = SPILL_CHECKS - 1;
                h.behind_at = now;
                if h.satellite {
                    h.cap = Some(mine.len());
                    continue;
                }
                let cap = (h.cap.unwrap_or(copy.min(streams)) / 2).max(1);
                h.cap = Some(cap);
                spill.extend(mine.iter().skip(cap).map(|&s| (peer, s)));
            }
        }
        // A capped holder's copy is whole across it and its satellites: what
        // it doesn't hold spills too, the streams fewest hold first.
        let mut on: Vec<usize> = self
            .s
            .streams
            .iter()
            .map(|st| st.subscribers.len())
            .collect();
        let primaries: Vec<PeerKey> = self
            .channels
            .iter()
            .filter(|(_, c)| c.push.as_ref().is_some_and(|pc| pc.holder.primary()))
            .map(|(&p, _)| p)
            .collect();
        let capped: Vec<PeerKey> = self
            .channels
            .iter()
            .filter(|(_, c)| {
                c.push
                    .as_ref()
                    .is_some_and(|pc| pc.holder.primary() && pc.holder.cap.is_some())
            })
            .map(|(&p, _)| p)
            .collect();
        let Some(a) = self.s.push.as_mut().and_then(|p| p.alloc.as_mut()) else {
            return;
        };
        for k in spill {
            a.spilled.entry(k).or_insert(None);
        }
        // A release ends when its holder goes or asks for the stream again.
        a.released.retain(|&(h, s)| {
            primaries.contains(&h) && !held.get(&h).is_some_and(|v| v.contains(&s))
        });
        // What the satellites of a holder that left keep goes to a capped
        // holder whose copy lacks it.
        let sub = |p: PeerKey, s: Stream| held.get(&p).is_some_and(|v| v.contains(&s));
        let mut need: BTreeMap<PeerKey, usize> = capped
            .iter()
            .map(|&p| {
                let mine = held.get(&p).map_or(0, Vec::len);
                let out = a.spilled.keys().filter(|&&(h, _)| h == p).count();
                (p, copy.min(streams).saturating_sub(mine + out))
            })
            .collect();
        let orphans: Vec<((PeerKey, Stream), PeerKey)> = a
            .spilled
            .iter()
            .filter(|&(&(h, _), _)| !capped.contains(&h) && !primaries.contains(&h))
            .filter_map(|(&k, &t)| Some((k, t?)))
            .filter(|&((_, s), t)| sub(t, s))
            .collect();
        for ((from, s), t) in orphans {
            let to = need.iter().find(|&(&p, &n)| {
                n > 0 && p != t && !sub(p, s) && !a.spilled.contains_key(&(p, s))
            });
            if let Some((&p, _)) = to {
                a.spilled.remove(&(from, s));
                a.spilled.insert((p, s), Some(t));
                if let Some(n) = need.get_mut(&p) {
                    *n -= 1;
                }
            }
        }
        for peer in capped {
            let mine = held.get(&peer).map_or(&[][..], Vec::as_slice);
            let need = need.get(&peer).copied().unwrap_or(0);
            let mut free: Vec<(usize, Stream)> = (0..streams as Stream)
                .filter(|s| !mine.contains(s) && !a.spilled.contains_key(&(peer, *s)))
                .map(|s| (on.get(usize::from(s)).copied().unwrap_or(0), s))
                .collect();
            free.sort();
            for &(_, s) in free.iter().take(need) {
                a.spilled.insert((peer, s), None);
                if let Some(n) = on.get_mut(usize::from(s)) {
                    *n += 1;
                }
            }
        }
        // Make-before-break: a holder past its cap gives a stream up once its
        // satellite subscribed to it; a satellite gives it back once the
        // holder, with room again, did.
        let mut close: Vec<(PeerKey, Stream)> = Vec::new();
        let mut counts: BTreeMap<PeerKey, usize> =
            held.iter().map(|(&p, v)| (p, v.len())).collect();
        let records: Vec<((PeerKey, Stream), Option<PeerKey>)> =
            a.spilled.iter().map(|(&k, &v)| (k, v)).collect();
        for ((from, s), to) in records {
            let holder = self
                .channels
                .get(&from)
                .and_then(|c| c.push.as_ref())
                .map(|pc| pc.holder);
            let Some(h) = holder.filter(|h| h.primary()) else {
                // Its satellites keep what they took for the next holder to
                // join while a copy is free; otherwise the copy went.
                match to.filter(|&t| sub(t, s)) {
                    Some(_) if free => {}
                    Some(t) => {
                        close.push((t, s));
                        a.spilled.remove(&(from, s));
                    }
                    None => {
                        a.spilled.remove(&(from, s));
                    }
                }
                continue;
            };
            let n = counts.get(&from).copied().unwrap_or(0);
            match to {
                Some(t) if sub(t, s) && sub(from, s) => {
                    if h.cap.is_some_and(|c| n > c) {
                        close.push((from, s));
                        *counts.entry(from).or_default() -= 1;
                    } else {
                        close.push((t, s));
                        a.spilled.remove(&(from, s));
                    }
                }
                Some(t) if !sub(t, s) => {
                    if sub(from, s) && h.cap.is_none_or(|c| n <= c) {
                        a.spilled.remove(&(from, s));
                    } else {
                        a.spilled.insert((from, s), None);
                    }
                }
                None if sub(from, s) && h.cap.is_none_or(|c| n <= c) => {
                    a.spilled.remove(&(from, s));
                }
                _ => {}
            }
        }
        for (peer, stream) in close {
            self.close_subscriber(peer, stream, SeedClose::Spill, now, q);
            let key = self.s.key;
            let room = self
                .channels
                .get(&peer)
                .and_then(|c| c.push.as_ref())
                .and_then(|pc| pc.holder.cap)
                .unwrap_or(streams) as u64;
            self.s.tap.emit(key, Some(peer), || TapKind::Shed {
                stream,
                why: Shed::SeedBudget { room },
            });
        }
    }

    /// The reports' verdicts on the holders; see the module docs. Bars
    /// those most reporters saw push nothing, and returns how many.
    fn judge(&mut self, now: Time, q: &mut impl PeerTaskQueue) -> usize {
        // One vote per reporter and subject, over both buckets.
        let mut votes: BTreeMap<(PeerKey, PeerKey), Votes> = BTreeMap::new();
        for (&reporter, c) in &self.channels {
            let Some(pc) = c.push.as_ref() else {
                continue;
            };
            for x in pc.heard.slots.iter().flatten().flatten() {
                let v = x.votes.window(now);
                if v != Votes::default() {
                    votes.entry((x.subject, reporter)).or_default().add(v);
                }
            }
        }
        let mut by_subject: BTreeMap<PeerKey, Vec<Votes>> = BTreeMap::new();
        for ((subject, _), v) in votes {
            if v.expected >= MIN_REPORTED {
                by_subject.entry(subject).or_default().push(v);
            }
        }

        let mut forget: Vec<PeerKey> = Vec::new();
        let mut unserved: Vec<(PeerKey, usize)> = Vec::new();
        for (&peer, c) in &mut self.channels {
            let Some(h) = c.push.as_mut().map(|pc| &mut pc.holder) else {
                continue;
            };
            let mine = by_subject.get(&peer).map_or(&[][..], Vec::as_slice);
            let n = mine.len();
            h.reporters = u8::try_from(n).unwrap_or(u8::MAX);
            let served = mine
                .iter()
                .filter(|v| v.hits as f64 >= SERVED_SHARE * v.expected as f64)
                .count();
            let none = mine
                .iter()
                .filter(|v| (v.pushed as f64) < UNSERVED_SHARE * v.expected as f64)
                .count();
            h.served = (n >= REPORT_QUORUM).then_some(served * 2 > n);
            let mut delays: Vec<f64> = mine.iter().filter_map(|v| v.hit_delays.mean()).collect();
            delays.sort_unstable_by(f64::total_cmp);
            h.delay = delays.get(delays.len() / 2).copied().map(from_ms);
            if !h.holds {
                continue;
            }
            if !h.kept_up() {
                forget.push(peer);
                continue;
            }
            if now - h.joined < REPORT_PROBATION {
                continue;
            }
            if n >= REPORT_QUORUM && none * 2 > n {
                h.bar(now);
                unserved.push((peer, n));
                forget.push(peer);
            }
        }
        for &subject in &forget {
            for c in self.channels.values_mut() {
                if let Some(pc) = c.push.as_mut() {
                    pc.heard.forget(subject);
                }
            }
        }
        let key = self.s.key;
        for &(peer, n) in &unserved {
            self.s
                .tap
                .emit(key, Some(peer), || TapKind::HolderUnserved {
                    reporters: n as u64,
                });
            self.seed_barred(peer, SeedBar::Unserved, n, now);
            self.leave(peer, HolderLeft::Unserved, now, q);
        }
        unserved.len()
    }

    /// An adaptive seed asks each neighbour for reports every
    /// [`ASK_INTERVAL`], unless it has room for everyone.
    pub(crate) fn ask_reports(&mut self, now: Time, q: &mut impl PeerTaskQueue) {
        let unconstrained = self
            .s
            .push
            .as_ref()
            .and_then(|p| p.alloc.as_ref())
            .is_some_and(|a| a.unconstrained);
        if unconstrained {
            return;
        }
        let key = self.s.key;
        for (&peer, c) in &mut self.channels {
            if !c.handshake_received {
                continue;
            }
            let Some(h) = c.push.as_mut().map(|pc| &mut pc.holder) else {
                continue;
            };
            if now < h.ask_at {
                continue;
            }
            h.ask_at = now + ASK_INTERVAL;
            c.extra.ask = true;
            q.enqueue(peer, key);
        }
    }

    /// An ANNOUNCE from `peer`. Without entries or stream items it asks for
    /// our reports; an adaptive seed keeps the items, then tallies the
    /// entries that pass its checks. Entries past [`report_entry_limit`] and
    /// items past [`report_stream_limit`] per check are ignored. False if
    /// an entry or item within them was invalid: about its sender, or past
    /// the stream count.
    pub(crate) fn handle_announce(&mut self, peer: PeerKey, a: Announce<'_>, now: Time) -> bool {
        let Some(c) = self.channels.get_mut(&peer) else {
            return true;
        };
        if !c.handshake_received {
            return true;
        }
        if a.is_ask() {
            if !self.s.is_seed
                && let Some(pc) = c.push.as_mut()
            {
                pc.asked = now;
            }
            return true;
        }
        if !self.adaptive_seed() {
            return true;
        }
        let streams = self.s.stream_count;
        let limit = report_entry_limit(streams);
        let mut valid = true;
        if let Some(pc) = self.channels.get_mut(&peer).and_then(|c| c.push.as_mut()) {
            for x in a.streams() {
                pc.holder.items = pc.holder.items.saturating_add(1);
                if pc.holder.items > report_stream_limit(streams) {
                    continue;
                }
                if x.stream >= streams {
                    valid = false;
                    continue;
                }
                pc.heard
                    .add_first(usize::from(streams), x.stream, x.first, now);
            }
        }
        let mut counts = ReportCounters::default();
        for e in a.iter() {
            let Some(h) = self
                .channels
                .get_mut(&peer)
                .and_then(|c| c.push.as_mut())
                .map(|pc| &mut pc.holder)
            else {
                break;
            };
            h.entries = h.entries.saturating_add(1);
            if h.entries > limit {
                counts.invalid += 1;
                continue;
            }
            if e.stream >= streams {
                valid = false;
                counts.invalid += 1;
                continue;
            }
            let mut found = self
                .channels
                .iter()
                .filter(|(_, c)| c.id.as_deref() == Some(e.parent))
                .map(|(&k, _)| k);
            let (Some(subject), None) = (found.next(), found.next()) else {
                counts.unknown += 1;
                continue;
            };
            if subject == peer {
                valid = false;
                counts.invalid += 1;
                continue;
            }
            let start = self
                .channels
                .get(&subject)
                .and_then(|c| c.push.as_ref())
                .and_then(|pc| pc.tenure.start(e.stream));
            let vote = Votes::from_entry(&e, start);
            match self.check_report(peer, subject, &e, vote, now) {
                Err(why) => why.count(&mut counts),
                Ok(()) => {
                    counts.tallied += 1;
                    if let Some(pc) = self.channels.get_mut(&peer).and_then(|c| c.push.as_mut()) {
                        pc.heard
                            .add(usize::from(streams), e.stream, subject, vote, now);
                    }
                }
            }
        }
        if let Some(pc) = self.channels.get_mut(&peer).and_then(|c| c.push.as_mut()) {
            pc.holder.reports.add(&counts);
        }
        if let Some(a) = self.s.push.as_mut().and_then(|p| p.alloc.as_mut()) {
            a.stats.reports.add(&counts);
        }
        valid
    }

    /// The seed's own observations against `reporter`'s entry about
    /// `subject`, which casts `vote`; see the module docs.
    fn check_report(
        &self,
        reporter: PeerKey,
        subject: PeerKey,
        e: &AnnounceEntry<'_>,
        vote: Votes,
        now: Time,
    ) -> Result<(), Unheard> {
        let fed = |peer: PeerKey| {
            self.s
                .streams
                .get(usize::from(e.stream))
                .is_some_and(|st| st.subscribers.iter().any(|x| x.channel == peer))
        };
        if fed(reporter) {
            return Err(Unheard::ReporterFed);
        }
        if !fed(subject) {
            return Err(Unheard::SubjectUnfed);
        }
        let Some(pc) = self
            .channels
            .get(&reporter)
            .and_then(|c| c.push.as_ref())
            .filter(|pc| pc.announces(e.stream, now))
        else {
            return Err(Unheard::ReporterSilent);
        };
        let mut v = pc.heard.about(e.stream, subject, now);
        v.add(vote);
        check_delays(
            pc.heard.first(e.stream, now),
            v.hit_delays,
            v.repairs,
            e.misses > e.hits,
        )
    }

    /// `peer` stops being a holder (`why`): every subscription it has goes.
    fn leave(&mut self, peer: PeerKey, why: HolderLeft, now: Time, q: &mut impl PeerTaskQueue) {
        if let Some(pc) = self.channels.get_mut(&peer).and_then(|c| c.push.as_mut()) {
            pc.holder.holds = false;
            pc.holder.satellite = false;
            pc.tenure = Tenure::default();
        }
        let PeerSwarmScheduler { s, channels } = self;
        s.tap.emit(s.key, Some(peer), || TapKind::HolderLeft {
            why,
            copies: s
                .push
                .as_ref()
                .and_then(|p| p.alloc.as_ref())
                .map_or(0, |a| a.copies as u64),
            rtt: channels
                .get(&peer)
                .and_then(|c| c.push.as_ref())
                .and_then(|pc| pc.holder.min_rtt(now)),
        });
        if self.s.seed_log.is_some() {
            let rtt = self
                .channels
                .get(&peer)
                .and_then(|c| c.push.as_ref())
                .and_then(|pc| pc.holder.min_rtt(now));
            let (holders, copies) = (self.holders(), self.copies());
            self.s
                .seed_decide(now, Some(peer), |_| SeedDecisionKind::HolderLeft {
                    why,
                    rtt,
                    holders,
                    copies,
                });
        }
        let streams: Vec<Stream> = self
            .s
            .streams
            .iter()
            .enumerate()
            .filter(|(_, st)| st.subscribers.iter().any(|x| x.channel == peer))
            .map(|(i, _)| i as Stream)
            .collect();
        for stream in streams {
            let key = self.s.key;
            self.s.tap.emit(key, Some(peer), || TapKind::Shed {
                stream,
                why: Shed::HolderLeft,
            });
            self.close_subscriber(peer, stream, SeedClose::Left(why), now, q);
        }
    }

    /// Reports a holder whose channel is closing, at `now`.
    pub(crate) fn tap_holder_closed(&mut self, peer: PeerKey, now: Time) {
        if !self.s.tap.is_on() && self.s.seed_log.is_none() {
            return;
        }
        let Some(h) = self
            .channels
            .get(&peer)
            .and_then(|c| c.push.as_ref())
            .map(|pc| pc.holder)
            .filter(|h| h.holds)
        else {
            return;
        };
        let copies = self
            .s
            .push
            .as_ref()
            .and_then(|p| p.alloc.as_ref())
            .map_or(0, |a| a.copies as u64);
        let key = self.s.key;
        self.s.tap.emit(key, Some(peer), || TapKind::HolderLeft {
            why: HolderLeft::Closed,
            copies,
            rtt: h.rtt.or(h.rtt_before),
        });
        if self.s.seed_log.is_some() {
            let holders = self.holders() - usize::from(h.primary());
            self.s
                .seed_decide(now, Some(peer), |_| SeedDecisionKind::HolderLeft {
                    why: HolderLeft::Closed,
                    rtt: h.min_rtt(now),
                    holders,
                    copies: copies as usize,
                });
        }
    }

    /// Fixes the peers a seed pushes each stream to, one list per stream
    /// (`None` lifts the pin): subscribers outside it are closed. False if
    /// this isn't a hybrid seed.
    pub(crate) fn pin_allocation(
        &mut self,
        pin: Option<Vec<Vec<PeerKey>>>,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) -> bool {
        if !self.s.is_seed {
            return false;
        }
        let Some(p) = self.s.push.as_mut() else {
            return false;
        };
        p.pin = pin;
        let Some(pin) = p.pin.as_ref() else {
            return true;
        };
        let mut outside = Vec::new();
        for (i, st) in self.s.streams.iter().enumerate() {
            for sub in &st.subscribers {
                if !pin.get(i).is_some_and(|v| v.contains(&sub.channel)) {
                    outside.push((sub.channel, i as Stream));
                }
            }
        }
        for (peer, stream) in outside {
            self.close_subscriber(peer, stream, SeedClose::Pin, now, q);
        }
        true
    }

    /// The copies in effect; zero before the allocation starts.
    fn copies(&self) -> usize {
        self.s
            .push
            .as_ref()
            .and_then(|p| p.alloc.as_ref())
            .map_or(0, |a| a.copies)
    }

    /// With the seed log on, `peer` joined as a holder (`satellite`, at
    /// round trip `rtt`) at `now`.
    fn seed_joined(&mut self, peer: PeerKey, satellite: bool, rtt: Option<Duration>, now: Time) {
        if self.s.seed_log.is_none() {
            return;
        }
        let (holders, copies) = (self.holders(), self.copies());
        self.s
            .seed_decide(now, Some(peer), |_| SeedDecisionKind::HolderJoined {
                satellite,
                rtt,
                holders,
                copies,
            });
    }

    /// With the seed log on, `peer`, just barred by `why`, at `now`.
    fn seed_barred(&mut self, peer: PeerKey, why: SeedBar, reporters: usize, now: Time) {
        let Some(h) = self
            .channels
            .get(&peer)
            .and_then(|c| c.push.as_ref())
            .map(|pc| pc.holder)
        else {
            return;
        };
        self.s
            .seed_decide(now, Some(peer), |_| SeedDecisionKind::Barred {
                why,
                until: h.barred_until,
                bars: h.bars,
                reporters,
            });
    }

    /// A seed under [`SeedQos::ByAllocation`] raises each channel's weight
    /// in `weights` to its share of the streams pushed to it (at least the
    /// minimum). False, touching nothing, for any other swarm.
    pub(crate) fn seed_weights(&self, weights: &mut BTreeMap<PeerKey, u64>) -> bool {
        let s = &self.s;
        if !s.is_seed || s.push.is_none() || s.seed.qos != SeedQos::ByAllocation {
            return false;
        }
        let mut held: BTreeMap<PeerKey, u64> = BTreeMap::new();
        for st in &s.streams {
            for sub in &st.subscribers {
                *held.entry(sub.channel).or_default() += 1;
            }
        }
        let n = u64::from(s.stream_count.max(1));
        for &peer in self.channels.keys() {
            let h = held.get(&peer).copied().unwrap_or(0);
            let w = (MAX_PEER_QOS_WEIGHT * h / n).max(MIN_PEER_QOS_WEIGHT);
            let e = weights.entry(peer).or_insert(0);
            *e = (*e).max(w);
        }
        true
    }

    /// Whether our subscribers changed since the last call, for a hybrid
    /// seed under [`SeedQos::ByAllocation`]: its weights follow them.
    pub(crate) fn take_seed_weights_changed(&mut self) -> bool {
        let s = &mut self.s;
        let changed = std::mem::take(&mut s.subscribers_changed);
        changed && s.is_seed && s.push.is_some() && s.seed.qos == SeedQos::ByAllocation
    }

    /// A seed's view of its neighbours; `None` for any other swarm.
    pub(crate) fn seed_allocation(&self, now: Time) -> Option<SeedAllocationStats> {
        let s = &self.s;
        if !s.is_seed {
            return None;
        }
        let p = s.push.as_ref()?;
        let neighbours = self
            .channels
            .iter()
            .map(|(&peer, c)| SeedNeighbour {
                peer,
                streams: s
                    .streams
                    .iter()
                    .enumerate()
                    .filter(|(_, st)| st.subscribers.iter().any(|x| x.channel == peer))
                    .map(|(i, _)| i as Stream)
                    .collect(),
                lags: c.push.as_ref().map_or_else(Vec::new, |pc| {
                    (0..s.stream_count)
                        .map(|i| pc.heard.first(i, now).mean().map(from_ms))
                        .collect()
                }),
                rtt: c.controller.rtt(),
                min_rtt: c.push.as_ref().and_then(|pc| pc.holder.min_rtt(now)),
                holder: c.push.as_ref().is_some_and(|pc| pc.holder.holds),
                barred: c.push.as_ref().is_some_and(|pc| pc.holder.barred(now)),
                reporters: c
                    .push
                    .as_ref()
                    .map_or(0, |pc| usize::from(pc.holder.reporters)),
                served: c.push.as_ref().and_then(|pc| pc.holder.served),
                report_delay: c.push.as_ref().and_then(|pc| pc.holder.delay),
                kept_up: c.push.as_ref().is_some_and(|pc| pc.holder.kept_up()),
                reports: c
                    .push
                    .as_ref()
                    .map_or_else(ReportCounters::default, |pc| pc.holder.reports),
            })
            .collect();
        let mut out = SeedAllocationStats {
            neighbours,
            ..Default::default()
        };
        if let Some(a) = p.alloc.as_ref() {
            out.budget = a.budget;
            out.window = a.window.copies;
            out.copies = a.copies;
            out.counters = a.stats;
        }
        Some(out)
    }
}

/// Whether an asker that `relays` reporters saw relay, at round trip
/// `rtt`, ranks ahead of the last holder kept (`kept_relays`, `kept_rtt`)
/// and takes its copy: more reporters saw it relay, or as many and its
/// round trip is [`NEAR_MARGIN`] (or a tenth) shorter. One that ranks
/// behind would be the holder past the copies once it subscribed.
fn moves_in(relays: u8, rtt: Duration, kept_relays: u8, kept_rtt: Option<Duration>) -> bool {
    match relays.cmp(&kept_relays) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => kept_rtt.is_none_or(|f| rtt + NEAR_MARGIN.max(f / 10) < f),
    }
}

/// The tap's [`TapKind::SeedBudget`] of `a` as `cause` left it: `upload` the
/// budget's reading (`UploadInfo::for_budget`), `stream_rate` the store rate
/// a check read and `early_rate` the store rate since the first chunk.
fn budget_event(
    a: &Allocator,
    cause: BudgetCause,
    upload: &UploadInfo,
    stream_rate: Option<f64>,
    early_rate: Option<f64>,
) -> TapKind {
    TapKind::SeedBudget {
        cause,
        budget: a.budget as u64,
        copies: a.copies as u64,
        streams: a.streams as u64,
        capacity: upload.capacity().map(|c| c as u64),
        budget_capacity: a.measured.then_some(a.capacity),
        stream_rate: stream_rate.map(|r| r as u64),
        early_rate: early_rate.map(|r| r as u64),
        others: upload.others as u64,
    }
}

/// The seed log's row of the allocation `a` at `phase`, with `holders` of
/// a copy and a check's `signals`.
fn window_row(a: &Allocator, phase: WindowPhase, holders: usize, signals: Signals) -> SeedWindow {
    SeedWindow {
        phase,
        budget: a.budget,
        measured: a.measured,
        capacity: a.measured.then_some(a.capacity),
        copies: a.copies,
        streams: (a.streams != usize::MAX).then_some(a.streams),
        holders,
        pushed: signals.pushed,
        behind: signals.behind,
        overloaded: signals.overloaded,
        in_use: signals.in_use,
        saturated: signals.saturated,
        unconstrained: a.unconstrained,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_asker_moves_in_only_ranking_ahead_of_the_last_holder() {
        let ms = Duration::from_millis;
        // Nearer by the margin, as many reporters: it moves in.
        assert!(moves_in(0, ms(10), 0, Some(ms(100))));
        assert!(!moves_in(0, ms(95), 0, Some(ms(100))));
        // An unmeasured holder gives way to a measured asker.
        assert!(moves_in(0, ms(500), 0, None));
        // However near, an asker no reporter vouches for keeps behind a
        // holder that reporters saw relay: it would leave as soon as it
        // subscribed.
        assert!(!moves_in(0, ms(1), 2, Some(ms(150))));
        // More reporters win whatever the round trip.
        assert!(moves_in(3, ms(150), 2, Some(ms(10))));
    }

    #[test]
    fn the_round_trip_is_the_windowed_minimum() {
        let t = |s: i64| Time::from_unix_millis(1_000_000_000) + Duration::from_secs(s);
        let ms = Duration::from_millis;
        let mut h = Holder::default();
        assert_eq!(h.min_rtt(t(0)), None);
        h.round_trip(ms(50), t(0));
        h.round_trip(ms(30), t(1));
        h.round_trip(ms(80), t(2));
        assert_eq!(h.min_rtt(t(2)), Some(ms(30)));
        // The window before still counts ...
        h.round_trip(ms(60), t(10));
        assert_eq!(h.min_rtt(t(11)), Some(ms(30)));
        // ... and the one before that no longer does.
        h.round_trip(ms(70), t(20));
        assert_eq!(h.min_rtt(t(21)), Some(ms(60)));
        assert_eq!(h.min_rtt(t(31)), Some(ms(70)));
        assert_eq!(h.min_rtt(t(45)), None);
    }

    #[test]
    fn an_entry_votes_on_the_misses_of_its_subjects_tenure() {
        let entry = |misses: u64, oldest: Option<u64>| AnnounceEntry {
            stream: 0,
            hits: 2,
            late: 1,
            misses,
            oldest_miss: oldest.map(Bin),
            hit_delays: Delays::default(),
            repairs: Delays::default(),
            parent: &[1],
        };
        let vote = |misses: u64, oldest: Option<u64>, start: Option<u64>| {
            let v = Votes::from_entry(&entry(misses, oldest), start.map(Bin));
            (v.expected, v.hits, v.pushed)
        };
        // Misses from the start of the subject's tenure on count, and its
        // late pushes with them.
        assert_eq!(vote(3, Some(40), Some(40)), (5, 2, 3));
        assert_eq!(vote(3, Some(42), Some(40)), (5, 2, 3));
        // Misses from before, or with no start, don't: the entry counts as
        // its hits.
        assert_eq!(vote(3, Some(38), Some(40)), (2, 2, 2));
        assert_eq!(vote(3, Some(42), None), (2, 2, 2));
        // Late pushes without misses count.
        assert_eq!(vote(0, None, Some(40)), (2, 2, 3));
        assert_eq!(vote(0, None, None), (2, 2, 3));
    }

    #[test]
    fn a_tenure_starts_each_stream_at_its_latest_take() {
        let mut t = Tenure::default();
        assert_eq!(t.start(1), None);
        t.subscribed(2, 0, Bin(8), true);
        t.subscribed(2, 1, Bin(42), true);
        // A repeat request moves nothing; a take moves its stream's.
        t.subscribed(2, 1, Bin(50), false);
        assert_eq!((t.start(0), t.start(1)), (Some(Bin(8)), Some(Bin(42))));
        t.subscribed(2, 0, Bin(60), true);
        assert_eq!((t.start(0), t.start(1)), (Some(Bin(60)), Some(Bin(42))));
    }

    fn signals(pushed: usize, behind: usize, over: usize, in_use: usize, sat: bool) -> Signals {
        Signals {
            pushed,
            behind,
            overloaded: over,
            in_use,
            saturated: sat,
        }
    }

    #[test]
    fn the_window_doubles_while_pushes_keep_up() {
        let t = |s: i64| Time::from_unix_millis(1_000_000_000) + Duration::from_secs(s);
        let mut w = Window::new(t(0));
        // No pushes, no evidence.
        assert!(!w.update(signals(0, 0, 0, 0, false), 64, t(1)));
        assert_eq!(w.copies, 1);
        // It grows to at most twice the copies in use at this check and
        // the last, however idle the uplink reads: a copy in use for a
        // check, then two.
        assert!(!w.update(signals(1, 0, 0, 1, true), 64, t(2)));
        assert!(w.update(signals(1, 0, 0, 1, true), 64, t(3)));
        assert_eq!((w.copies, w.since), (2, t(3)));
        assert!(!w.update(signals(1, 0, 0, 1, false), 64, t(4)));
        // A wave that asked since the last check waits a check.
        assert!(!w.update(signals(2, 0, 0, 3, true), 64, t(5)));
        assert!(w.update(signals(2, 0, 0, 3, false), 64, t(6)));
        assert_eq!(w.copies, 4);
        assert!(w.update(signals(4, 0, 0, 4, false), 64, t(7)));
        assert_eq!(w.copies, 6);
        assert!(w.update(signals(4, 0, 0, 4, false), 64, t(8)));
        assert_eq!(w.copies, 8);
        // Up to the cap.
        assert!(w.update(signals(8, 0, 0, 8, false), 5, t(9)));
        assert_eq!(w.copies, 5);
        // A minority behind doesn't hold it back, and doubling stops at
        // twice the copies in use; a majority behind holds it.
        assert!(w.update(signals(3, 1, 0, 3, true), 64, t(10)));
        assert_eq!(w.copies, 6);
        assert!(!w.update(signals(10, 6, 0, 10, true), 64, t(11)));
    }

    #[test]
    fn the_window_halves_when_most_holders_are_overloaded() {
        let t = |s: i64| Time::from_unix_millis(1_000_000_000) + Duration::from_secs(s);
        let mut w = Window::new(t(-6));
        for (i, n) in [(-5, 1), (-4, 1), (-3, 2), (-2, 2), (-1, 4), (0, 4)] {
            w.update(signals(n, 0, 0, n, false), 64, t(i));
        }
        assert_eq!(w.copies, 8);
        // Overloaded on an uplink with idle time: their own paths.
        assert!(!w.update(signals(8, 8, 8, 8, false), 64, t(4)));
        // Behind on a saturated one holds it.
        assert!(!w.update(signals(8, 8, 4, 8, true), 64, t(5)));
        // Overloaded on a saturated one: halved, and doubling stops there.
        assert!(w.update(signals(8, 8, 5, 8, true), 64, t(6)));
        assert_eq!(w.copies, 4);
        // It then grows by one copy per probe interval.
        let probe = t(6) + WINDOW_PROBE;
        assert!(!w.update(signals(4, 0, 0, 4, true), 64, probe - Duration::SECOND));
        assert!(w.update(signals(4, 0, 0, 4, true), 64, probe));
        assert_eq!(w.copies, 5);
        assert!(!w.update(signals(5, 0, 0, 5, true), 64, probe + Duration::SECOND));
        // At one copy there is nothing to cut, and the next step doubles.
        let mut w = Window::new(t(0));
        assert!(!w.update(signals(1, 1, 1, 1, true), 64, t(1)));
        assert!(w.update(signals(1, 0, 0, 1, true), 64, t(2)));
        assert_eq!(w.copies, 2);
        assert!(!w.update(signals(1, 0, 0, 1, true), 64, t(3)));
    }

    /// The delays of `samples`, each shifted by `shift` milliseconds.
    fn delays(samples: &[i64], shift: i64) -> Delays {
        let mut d = Delays::default();
        for &x in samples {
            d.sample(x + shift);
        }
        d
    }

    /// A reporter's first copies, hits and repairs, in milliseconds by its
    /// clock.
    type Samples<'a> = (&'a [i64], &'a [i64], &'a [i64]);

    /// Rules 3 and 4 on `samples` shifted by `shift`, with more misses
    /// than hits or not.
    fn verdict(
        (first, hits, repairs): Samples<'_>,
        missing: bool,
        shift: i64,
    ) -> Result<(), Unheard> {
        check_delays(
            delays(first, shift),
            delays(hits, shift),
            delays(repairs, shift),
            missing,
        )
    }

    #[test]
    fn report_rules_hold_a_reporter_to_its_own_delays() {
        let hits: &[i64] = &[200, 210, 190, 220];
        let cases: [(Samples<'_>, bool, Result<(), Unheard>); 9] = [
            // First copies about as soon as the hits, or later: the parent's
            // relay, then pulls past its deadlines.
            ((&[200, 210, 260, 300], hits, &[]), false, Ok(())),
            ((&[175, 165, 170], hits, &[]), false, Ok(())),
            // Most of the stream well before the parent's hits: it comes
            // from elsewhere.
            (
                (&[60, 70, 80, 200], hits, &[]),
                false,
                Err(Unheard::TooEarly),
            ),
            // Misses whose repairs came past the deadline ...
            ((&[200, 400], hits, &[380, 420]), true, Ok(())),
            // ... and misses the reporter's delays don't show.
            (
                (&[200, 230], hits, &[220, 230]),
                true,
                Err(Unheard::MissesUnseen),
            ),
            // With fewer misses than hits the repairs aren't held to it.
            ((&[200, 230], hits, &[220, 230]), false, Ok(())),
            // Without hits, nothing in the reporter's clock to hold the rest
            // against: a holder that relays nothing.
            ((&[30, 40], &[], &[30, 40]), true, Ok(())),
            // Delays it didn't give.
            ((&[], hits, &[]), true, Ok(())),
            ((&[], &[], &[]), true, Ok(())),
        ];
        for (i, (d, missing, want)) in cases.into_iter().enumerate() {
            // The reporter's clock offset from the seed's drops out.
            for shift in [0, 5_000, -5_000] {
                assert_eq!(verdict(d, missing, shift), want, "{i} at {shift} ms");
            }
        }
    }
}
