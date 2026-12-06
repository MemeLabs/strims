// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The peer scheduler: what a swarm requests from, announces to and pushes
//! to each peer.
//!
//! `PeerSwarmScheduler` holds a swarm's shared state (`SwarmState`) and a
//! `PeerChannelScheduler` per peer. Channel methods take the shared state
//! and the peers' queues (a `PeerTaskQueue`) as arguments, so every method
//! is a plain `&mut` borrow.
//!
//! # Pull
//!
//! Each channel requests chunks its peer HAVEs and nobody was asked for
//! (`request_bins`), oldest request group first, up to its request window:
//! a [`RequestController`], LEDBAT's ([`Ledbat`]). A request not answered
//! within the window's request timeout is cancelled and becomes
//! requestable again.
//!
//! Constraints on what a channel asks for:
//!
//! - **Inside the peer's window.** Requests start at the peer's live window
//!   as its newest HAVE implies, moved on by the chunks the stream adds
//!   before an answer can arrive. A request for a chunk the peer has evicted
//!   is never answered and times out as a loss, so a channel that asked
//!   behind that point would never catch up.
//! - **Spread over a shared peer.** Within a group of [`REQUEST_GROUP`]
//!   chunks each node asks in its own random order, so nodes that hear of
//!   chunks from the same peer at the same time ask it for different ones
//!   and can trade the rest.
//! - **Away from peers that fail to deliver.** A bin whose request timed
//!   out, whose data was invalid, or whose push we gave up on is left to
//!   the other channels for `REQUEST_BACKOFF`, and every channel gets a
//!   write cycle, so a peer that announces chunks and withholds them can't
//!   keep them.
//! - **Enough to carry the stream.** LEDBAT's window has a floor of
//!   [`STREAM_WINDOW_FLOOR`] times the stream's bandwidth-delay product,
//!   and at least one chunk, which yields to losses
//!   ([`Ledbat::set_min_cwnd`]).
//! - **Flight that settles.** A request whose chunk arrived from another
//!   peer while this one never answered leaves the window's flight at its
//!   timeout without a loss signal; an answer unsets its request time, so a
//!   second copy doesn't count again.
//! - **Routed by expected delivery.** In [`PushMode::Hybrid`], a channel
//!   leaves a chunk to one expected to deliver it sooner, by their peers'
//!   measured answer times, its peer's announcement predicted from its
//!   announcement lag if it hasn't come ([`crate::swarm_controller::legacy::route`]).
//! - **A rewind's backlog after the live chunks.** Chunks before the
//!   store's window that a local reader moves back to
//!   ([`Runner::rewind`]) take the room a round's live requests leave,
//!   oldest group first, and live requests never go below them. They are
//!   for local readers alone: never announced, pushed to subscribers or
//!   counted in the hybrid's store rate, so no peer sees anything but the
//!   requests. The backlog ends when the store holds it all, or when a
//!   chunk it lacks is announced by no channel whose request floor is at
//!   or before it, nor follows one so announced in its munro (a munro's
//!   data-less chunks come with its chunks of data).
//!
//! In [`PushMode::EagerHave`] and [`PushMode::Hybrid`], HAVEs go out as soon
//! as chunks are stored and requests as soon as a HAVE makes chunks
//! requestable; in [`PushMode::Off`] both wait for the next tick. Every
//! chunk of a frame lands in the HAVE map before the driver polls, so an
//! eager channel writes once per frame handled, not once per chunk. A write
//! cycle per frame is a packet per frame on each link, which on a data
//! channel costs a packet's headers and a SACK back: at a seed from every
//! neighbour, and at a relay to every neighbour, a third of a 3 Mbit/s
//! uplink. So a HAVE waits for the next tick (or goes with what the channel
//! writes first) when it can:
//!
//! - in every mode, to a peer that announced the chunk itself: it can't
//!   request it;
//! - in [`PushMode::Hybrid`], to every peer but those the frame pushes to
//!   (the HAVE goes with the push), those whose channel opened within
//!   [`EAGER_HAVES_AFTER_OPEN`] (a viewer starting up requests what it
//!   hears of first) and those that requested from us within
//!   [`EAGER_HAVES_AFTER_REQUEST`] (they pull, and ask whoever announces
//!   first). The rest get the chunk pushed, and pull only what their
//!   parent misses, past its deadline.
//!
//! Elsewhere, a non-seed's HAVEs that would go alone wait [`HAVE_HOLD`]
//! for something to ride with: a peer's HAVE starts a write cycle at once to
//! request what it offers, and so does each chunk pushed to us, and a cycle
//! that requests nothing carries only our HAVEs, a frame to every
//! neighbour as each chunk arrives. Held, a neighbour gets them in a frame
//! that carries something else (a request, a push), or together at most
//! the hold after the first, so a viewer trades a frame per neighbour per
//! hold, not per chunk, at no cost to what HAVEs time: the seed's, a new
//! channel's and a recent requester's stay eager. HAVEs to the seed wait
//! too: it times its neighbours by the delays their reports give, not by
//! their HAVEs ([`push::seed`]).
//!
//! The hold is the receiver's call. Each channel has a pace each way,
//! prompt or lazy ([`HavePace`]): the one the peer asked of our HAVEs to
//! it with HAVE_PACE, and the one we ask of its HAVEs to us. A channel
//! starts prompt, and a HAVE_PACE goes only when ours changes, in a frame
//! that carries something else to the peer. To a peer that asked for lazy
//! HAVEs, lone HAVEs wait [`HAVE_LAZY_HOLD`] in place of [`HAVE_HOLD`],
//! the tick's included; they still ride any frame to the peer, and the
//! eager windows and the seed's rule still send them at once. A node
//! asks prompt HAVEs of every peer it pushes to: the peer's
//! frames back carry the acknowledgements of our pushes, and a reverse
//! path gone quiet leaves them to the transport's delayed-ACK timers, so
//! each push burst's last segment would wait for one. A viewer also asks
//! them of the neighbours whose timing its grafts, switches and pulls
//! read, and both ask lazy HAVEs of the rest ([`push`], Pace). A pace
//! changes only what its asker receives, so a wrong one harms only the
//! peer that asked for it.
//!
//! While a queue holds a relay's uplink (its links' latest round trips
//! stand [`QUEUE_FORMED`] above their bases), its HAVEs wait to every
//! peer but those the frame pushes to, and only for a frame that carries
//! something else to the peer, or the tick: a peer's HAVE starts a write
//! cycle at once to request what it offers, and one that requests nothing
//! would otherwise carry our waiting HAVEs alone, the neighbours' cycles
//! trading them between ticks. Thin relays that pull, as each asks the
//! others, would send a frame per chunk to every neighbour; a seed keeps
//! its HAVEs to those that pull from it eager, as they pull most from it.
//!
//! # Data-less chunks
//!
//! A unit signed early ends in data-less chunks ([`crate::integrity`]),
//! which the swarm stores with the unit or with the first of its chunks
//! to verify. We hold them as any other chunk: the have and request maps,
//! the live window, pull, push and the hybrid count them as arrived. But
//! they are never sent: no push, no answer, and no HAVE claims one, since a
//! peer that lacks their unit can't know them data-less and would ask for
//! them. A peer that gets any chunk of the unit holds them too. A REQUEST
//! for data-less chunks only is refused, and a wider one is answered with
//! its chunks of data. The hybrid's store rate counts them as stored: a
//! stream signed early is planned on its units' cadence, so the quiet
//! scenes of a stream whose bitrate swings don't open subscriptions its
//! loud ones can't carry.
//!
//! # Streams and push
//!
//! STREAM_REQUEST subscribes the requester to a stream: what we have of it
//! from the requested bin (at most a window back) is queued at high
//! priority, once (a push still queued to it stays, unless it has gone
//! stale: then it is queued afresh), and each new chunk of it is pushed as
//! it is stored. A repeat from the same or a later bin only moves the
//! subscription. STREAM_CANCEL unsubscribes, and leaves what is queued to
//! go. STREAM_OPEN is accepted only for a stream we requested from that
//! peer, and makes the peer the stream's source. Outside
//! [`PushMode::Hybrid`], a source's announced chunks that nobody else was
//! asked for are marked requested with no deadline and stay with it until
//! it sends STREAM_CLOSE or the channel closes; such a source exists only
//! after [`LegacyMut::request_stream`]. In `Hybrid` the [`push`] module
//! manages subscriptions, and every chunk expected by push has a deadline
//! after which pull takes it back.
//!
//! # Bounds on peer input
//!
//! Every per-message path costs at most O(live window) and usually O(new
//! bins), and every collection a peer can grow is bounded (each field
//! states its bound):
//!
//! - bins at or past [`MAX_BIN`] are ignored, and a REQUEST must also pass
//!   [`peer_bin_ok`] against the window;
//! - per channel, a peer's HAVEs are tracked only for the last
//!   [`HISTORY_WINDOWS`] windows before the highest bin it announced, so a
//!   HAVE of a huge bin costs at most that much;
//! - bin times are kept for the same span before the newest bin seen; a
//!   seed's are its publish times, which no HAVE sets or prunes;
//! - the swarm's have and request maps are pruned behind the store's
//!   window, so the HAVEs we send never claim more than a window behind it;
//! - a channel has at most [`max_pending_requests`] request deadlines, and a
//!   request round collects at most a frame of requests plus one request
//!   group per lane (live and a rewind's backlog);
//! - extra messages are deduplicated: a handshake, a restart, one pong,
//!   one ask for reports and one message per stream and direction; a
//!   report holds at most twice the stream count of entries;
//! - STREAM_REQUEST walks only the stream's own bins, and none on a repeat,
//!   and queues each once, so requesting and cancelling over and over
//!   queues no bin twice; STREAM_CLOSE walks only the bins left to
//!   sources, from the store's window;
//! - invalid data releases its bin only inside our window;
//! - routing keeps one route per channel, with one lag per stream.
//!
//! [`Ledbat::set_min_cwnd`]: crate::swarm_controller::legacy::ledbat::Ledbat::set_min_cwnd
//! [`LegacyMut::request_stream`]: crate::LegacyMut::request_stream
//! [`Runner::rewind`]: crate::Runner::rewind
//! [`peer_bin_ok`]: crate::peer_bin_ok

use std::collections::BTreeMap;

use strims_base::hash::IndexMap;
use strims_base::rng::DetRng;
use strims_base::stats::{Sma, WaitHistogram};
use strims_base::time::{Duration, Time};
use strims_binmap::{Bin, Cursor, IntersectionIter, Map};

use crate::MAX_BIN;
use crate::channel::MeteredWriter;
use crate::codec::{
    self, Announce, Cancel, Have, HavePace, MAX_PEER_ID, Message, MessageWriter, Ping, Pong,
    Request, Stream, StreamCancel, StreamClose, StreamOpen, StreamRequest,
};
use crate::integrity::ProtectionMethod;
use crate::options::{DeliveryMode, PushMode, SchedulingMethod, SeedPolicy};
use crate::push_read::{FrameMark, MIN_STREAMS, PushReads};
use crate::runner::{PeerKey, SwarmKey, TICK_INTERVAL};
#[cfg(test)]
use crate::store;
use crate::swarm::Swarm;
use crate::swarm_controller::ControlError;
use crate::swarm_controller::legacy::bin_queue::BinQueue;
use crate::swarm_controller::legacy::controller::RequestController;
use crate::swarm_controller::legacy::ledbat::Ledbat;
use crate::swarm_controller::legacy::route::{
    AnswerTime, PREDICT_SLACK, ROOM_FRESH, ROUTE_MARGIN, Route,
};
use crate::swarm_controller::legacy::scheduler::{PeerPriority, PeerTaskQueue, stream_bin_offset};
use crate::swarm_controller::legacy::time_set::TimeSet;
use crate::tap::{RequestRound, Tap, TapKind};
use crate::upload_meter::QUEUE_FORMED;

#[path = "scheduler_log.rs"]
pub mod log;
#[path = "scheduler_push.rs"]
pub mod push;
#[path = "scheduler_seed_log.rs"]
pub mod seed_log;

use push::{PushChannel, PushState};
use seed_log::SendFate;

/// How often the scheduler prunes state behind the window.
pub(crate) const SCHEDULER_GC_INTERVAL: Duration = Duration::from_secs(5);
/// How long a low latency reader waits on the first chunk missing after its
/// first read position before it moves on to its newest stored run
/// ([`PeerSwarmScheduler::settle_first_read`]): past the seconds such a
/// gap takes to fill when some neighbour fetches it, however slow the start.
pub(crate) const FIRST_GAP_WAIT: Duration = Duration::from_secs(5);
/// How long a channel waits for the peer's handshake before it sends
/// RESTART (again).
pub(crate) const SCHEDULER_RESTART_COOLDOWN: Duration = Duration::from_secs(1);
/// How often a channel that writes also pings.
pub(crate) const PING_INTERVAL: Duration = Duration::from_secs(1);
/// How long a channel leaves bins alone after its peer failed to deliver
/// them: two ticks, so every other channel gets a write cycle to request
/// them first.
pub(crate) const REQUEST_BACKOFF: Duration = Duration::from_millis(200);
/// How long a hybrid channel's HAVEs go at once after it opens ...
pub const EAGER_HAVES_AFTER_OPEN: Duration = Duration::from_secs(5);
/// ... and after each request its peer makes of us (see the
/// [module docs](self)).
pub const EAGER_HAVES_AFTER_REQUEST: Duration = Duration::from_secs(2);

/// How many live windows of a peer's HAVEs, and of bin times, are tracked
/// behind the highest bin seen.
pub const HISTORY_WINDOWS: u64 = 2;

/// Chunks per request group: a channel requests groups in stream order
/// and the chunks within a group in its node's own random order, so nodes
/// asking the same peer ask for different chunks. Larger groups decorrelate
/// more; smaller ones delay the reader's next chunk less when a window
/// can't take a whole group.
pub const REQUEST_GROUP: u64 = 64;

pub use crate::swarm_controller::legacy::controller::{
    STREAM_WINDOW_FLOOR, STREAM_WINDOW_FLOOR_RTT,
};

/// The group of chunk bin `b`.
fn request_group(b: Bin) -> u64 {
    b.base_offset() / REQUEST_GROUP
}

/// Where chunk bin `b` comes in a request round: its group, then its
/// place in `order` within the group.
fn request_key(order: &[u8], b: Bin) -> (u64, u8) {
    let o = b.base_offset();
    let i = usize::try_from(o % REQUEST_GROUP).unwrap_or(0);
    (o / REQUEST_GROUP, order.get(i).copied().unwrap_or(0))
}

/// The smallest REQUEST: type byte, one-byte bin and timestamp varints.
const MIN_REQUEST_LEN: usize = 3;

/// A swarm's requests in flight on all its channels together are at most
/// what it took in over this long ...
pub const FLIGHT_HORIZON: Duration = Duration::SECOND;
/// ... or this many bytes. Each channel's LEDBAT window sizes against its
/// own delay samples, from a base delay that is the least of four
/// minutes: a node whose downlink stands full from its start (one short
/// of the stream) reads no queue on any channel and lets every window
/// grow, and its neighbours' answers back up their uplinks behind its
/// downlink (strims-sim's slow viewer kept about 630 KB of requests in
/// flight on a 125 KB/s downlink).
pub const FLIGHT_FLOOR: i64 = 128 * 1024;
/// Candidate bins kept allocated between request rounds.
const CANDIDATE_CAPACITY: usize = 256;

/// The most request deadlines a channel tracks: one live window of
/// chunks. Requests beyond it wait for deadlines to pass, as if the
/// congestion window were full.
pub fn max_pending_requests(live_window: u64) -> usize {
    usize::try_from(live_window).unwrap_or(usize::MAX)
}

/// What [`PeerSwarmScheduler::handle_stream_open`] made of a STREAM_OPEN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamOpenOutcome {
    /// The peer is the stream's source now.
    Accepted,
    /// The channel has no handshake from the peer, yet or since the stream
    /// restarted, or there is no channel: no request of ours can be waiting
    /// for the open. Ignored without counting: after a restart, answers to
    /// requests from the old stream land here.
    BeforeHandshake,
    /// For a stream we asked the peer for: one we aren't waiting on,
    /// ignored, or one in hybrid mode too far past what we asked, a decline
    /// (`ChannelMetrics::stale_stream_open`).
    Stale,
    /// Unsolicited or out of bounds, ignored (`ChannelMetrics::rejected`).
    Rejected,
}

/// Per stream, what we last sent (or queued) the peer about it. Answers
/// don't change it. A STREAM_OPEN we aren't waiting on is invalid input
/// only for a stream we never asked the peer for: an OPEN says nothing of
/// which of our requests it answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum OpenRace {
    /// Never asked on this channel.
    #[default]
    None,
    /// A STREAM_REQUEST, not cancelled since.
    Requested,
    /// A STREAM_CANCEL after a request.
    Cancelled,
}

/// Why [`PeerSwarmScheduler::write_data`] wrote nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WriteDataError {
    /// The frame is full; the bin (or its parts) went back to the front of
    /// the queue.
    NotEnoughSpace,
    /// The bin can't be sent (not stored, integrity missing, or a chunk
    /// too large for an empty frame); it was dropped.
    Dropped,
}

/// A channel subscribed to a stream, from `start_bin`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StreamSubscription {
    pub(crate) start_bin: Bin,
    pub(crate) channel: PeerKey,
    /// Hybrid: accepted beyond the interior stream (shed first).
    pub(crate) extra: bool,
    /// Hybrid: when it was accepted (the newest is shed first).
    pub(crate) since: Time,
}

/// A stream's push state: who pushes it to us and whom we push it to.
#[derive(Clone, Debug, Default)]
pub(crate) struct PeerSchedulerStream {
    /// The channel pushing this stream to us.
    pub(crate) source: Option<StreamSubscription>,
    /// The channels we push this stream to. Bound: one per channel.
    pub(crate) subscribers: Vec<StreamSubscription>,
    /// The newest chunk of the stream we hold.
    pub(crate) head: Option<Bin>,
}

impl PeerSchedulerStream {
    /// Subscribes `channel` from `b`, replacing its earlier subscription.
    fn add_subscriber(&mut self, channel: PeerKey, b: Bin, extra: bool, since: Time) {
        self.remove_subscriber(channel);
        self.subscribers.push(StreamSubscription {
            start_bin: b,
            channel,
            extra,
            since,
        });
    }

    /// Unsubscribes `channel`; true if it was subscribed.
    fn remove_subscriber(&mut self, channel: PeerKey) -> bool {
        let i = self.subscribers.iter().position(|s| s.channel == channel);
        if let Some(i) = i {
            self.subscribers.swap_remove(i);
        }
        i.is_some()
    }
}

/// The swarm-wide part of the scheduler, shared by its channels.
#[derive(Debug)]
pub(crate) struct SwarmState {
    pub(crate) key: SwarmKey,

    stream_count: u16,
    stream_bits: u64,
    signature_layer: u64,
    /// When each bin was first seen. Bound: [`HISTORY_WINDOWS`] windows
    /// before `bin_times_max`.
    bin_times: TimeSet,
    bin_times_max: Bin,

    peer_have_chunk_rate: Sma,
    peer_max_have_bin: Bin,
    /// New verified data taken in, in bytes, and the requests in flight on
    /// the other channels than the one writing ([`FLIGHT_HORIZON`]).
    taken_in: Sma,
    flight_others: i64,

    /// The chunks we have. Bound: pruned one window behind the store's.
    pub(crate) have_bins: Map,
    /// The chunks our HAVEs may claim: `have_bins` less the data-less
    /// ones. Bound: as `have_bins`.
    pub(crate) announce_bins: Map,
    pub(crate) have_bin_max: Bin,
    pub(crate) wasted_chunks: u64,
    /// Requests that timed out unanswered.
    requests_timed_out: u64,
    /// Chunks written to peers, pushes included, and the pushes alone.
    chunks_sent: u64,
    pushed_chunks: u64,
    /// Requests queued to answer, those a full queue refused, and answers
    /// dropped unwritten ([`TapKind::DataDropped`]).
    answers_queued: u64,
    answers_refused: u64,
    answers_dropped: u64,
    /// How long pushes (hybrid only) and answers waited from queued, or the
    /// request's arrival, to written.
    push_wait: WaitHistogram,
    answer_wait: WaitHistogram,
    /// The chunks written to anyone. Bound: pruned behind the store's
    /// window at GC.
    sent_bins: Map,
    /// Per channel, what routing predicts its deliveries from
    /// ([`crate::swarm_controller::legacy::route`]). Bound: one per channel.
    route: BTreeMap<PeerKey, Route>,
    distinct_chunks_sent: u64,

    /// Bins requested from someone or had. Bound: filled before the store's
    /// window; the rest is the window plus outstanding requests.
    pub(crate) request_bins: Map,
    /// Bins left to a stream's source outside the hybrid: requested on its
    /// behalf, with no deadline. Bound: a subset of `request_bins` (pruned
    /// behind the store's window at GC, cleared on arrival).
    source_bins: Map,
    pub(crate) streams: Vec<PeerSchedulerStream>,
    /// Streams with a source: the source marking walk in `handle_have`
    /// runs only while there are any.
    stream_sources: usize,

    chunk_size: usize,
    /// The live window in bins (twice the chunks).
    live_window: Bin,
    /// The live window in chunks.
    window: u64,
    delivery_mode: DeliveryMode,

    pub(crate) first_chunk_set: bool,
    /// The chunk a low latency reader waits on after its first read
    /// position, and since when, until it comes
    /// ([`PeerSwarmScheduler::settle_first_read`]).
    first_gap: Option<(Bin, Time)>,

    next_gc_time: Time,

    /// A random permutation of the chunk offsets in a request group: the
    /// order in which this node requests a group's chunks.
    /// Bound: [`REQUEST_GROUP`] entries.
    request_order: Vec<u8>,

    /// How push mixes into pull.
    mode: PushMode,
    /// The node publishes the swarm (`SchedulingMethod::SEED`).
    is_seed: bool,
    /// How a hybrid seed spends its upload.
    seed: SeedPolicy,
    /// The hybrid's state, with [`PushMode::Hybrid`] only.
    push: Option<PushState>,
    /// Decisions for the driver's capture.
    pub(crate) tap: Tap,
    /// With the forecast log on ([`crate::Legacy::set_forecasts`]), each
    /// announcement-lag sample since the driver last took them. Bound:
    /// [`FORECAST_CAP`], past which samples are counted in
    /// `forecasts_lost` instead.
    pub(crate) forecasts: Option<Vec<LagForecast>>,
    pub(crate) forecasts_lost: u64,
    /// With the forecast or the request log on, each chunk stored since
    /// the driver last took them, and when: what the logs' samples
    /// forecast, with the chunk's timeline here ([`log::Held`]). Bound: as
    /// `forecasts`, past which they're counted in `held_lost`.
    pub(crate) held_log: Option<Vec<log::Held>>,
    pub(crate) held_lost: u64,
    /// With the held log on, what was noted of each chunk not yet stored
    /// ([`log::HeldMarks`]). Bound: the window.
    pub(crate) held_marks: BTreeMap<Bin, log::HeldMarks>,
    /// With the request log on ([`crate::Legacy::set_request_log`]), each
    /// chunk a HAVE first announced on a channel since the driver last
    /// took them ([`log::HaveRecord`]). Bound: as `forecasts`, past which
    /// they're counted in `haves_lost`.
    pub(crate) have_log: Option<Vec<log::HaveRecord>>,
    pub(crate) haves_lost: u64,
    /// With the request log on, the requests out and those ended since the
    /// driver last took them ([`log::RequestRecord`]).
    pub(crate) request_log: Option<log::RequestLog>,
    /// Scratch for the request log: the chunks a channel's request round
    /// just asked for, with their timeouts, for the swarm to record with
    /// the rivals it weighed. Bound: one round's requests; empty with the
    /// log off.
    requests_sent: Vec<(Bin, Duration)>,
    /// At a seed with the request log on, its decisions and sends since
    /// the driver last took them ([`seed_log`]).
    pub(crate) seed_log: Option<seed_log::SeedLog>,
    /// With the parent log on ([`crate::Legacy::set_parent_log`]), each
    /// change of a stream's open parent since the driver last took them.
    pub(crate) parent_log: Option<push::ParentLog>,
    /// Our subscribers changed since the runner last asked.
    subscribers_changed: bool,
    /// PUSH_READs are on ([`crate::Runner::set_push_read`]) ...
    push_read: bool,
    /// ... and then the frame being handled ([`PeerSwarmScheduler::begin_frame`]).
    frame: Option<FrameMark>,
    /// The utilization targets admission, shedding and the seed's budget go
    /// by ([`crate::Runner::set_utilization_margin`]).
    pub(crate) targets: push::UtilizationTargets,

    /// A rewind's backlog ([`PeerSwarmScheduler::open_backlog`]), kept
    /// after it ends until the store's window passes it.
    backlog: Option<Backlog>,
    /// The backlog chunks we hold: never announced, pushed or counted in
    /// the store rate. Bound: pruned with `have_bins`.
    unannounced: Map,
}

/// Chunks `[from, to)` before the store's window, fetched for local
/// readers only ([`PeerSwarmScheduler::open_backlog`]). Requests for them
/// go out after the live chunks', and live requests never go below `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Backlog {
    from: Bin,
    to: Bin,
    /// The store is still waiting for them.
    pending: bool,
}

impl SwarmState {
    /// Whether a queue holds a relay's uplink: its links' latest round
    /// trips stand [`QUEUE_FORMED`] above their bases. Its HAVEs then
    /// wait for a frame or the tick (see the [module docs](self)).
    fn uplink_queued(&self) -> bool {
        !self.is_seed
            && self
                .push
                .as_ref()
                .is_some_and(|p| p.upload.latest_delay.is_some_and(|d| d >= QUEUE_FORMED))
    }

    /// The stream of chunk bin `b`: chunk `i` is stream
    /// `i % stream_count`.
    pub(crate) fn bin_stream(&self, b: Bin) -> Stream {
        ((b.0 >> 1) & self.stream_bits) as Stream
    }

    /// With the seed log on, records the decision `kind` makes about
    /// `peer` (`None`: about the allocation) at `at`.
    pub(crate) fn seed_decide(
        &mut self,
        at: Time,
        peer: Option<PeerKey>,
        kind: impl FnOnce(&SwarmState) -> seed_log::SeedDecisionKind,
    ) {
        if self.seed_log.is_some() {
            let k = kind(self);
            if let Some(l) = self.seed_log.as_mut() {
                l.decide(at, peer, k);
            }
        }
    }

    /// What `c`'s channel says of chunk `x` for the seed log: its peer's
    /// HAVEs announced it, and the peer is subscribed to its stream.
    pub(crate) fn send_state(&self, c: &PeerChannelScheduler, x: Bin) -> seed_log::SendState {
        let stream = self.bin_stream(x);
        seed_log::SendState {
            declared: c.peer_have_bins.filled_at(x),
            subscribed: self
                .streams
                .get(usize::from(stream))
                .is_some_and(|st| st.subscribers.iter().any(|sub| sub.channel == c.peer)),
        }
    }

    /// With the seed log on, ends the send of each chunk of `b` to `peer`
    /// (a push at [`PeerPriority::High`], else an answer), queued or asked
    /// at `t`, as `fate` at `now`, its chunks sharing the `bytes` written;
    /// `c` is the peer's channel, if it has one.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn seed_sent(
        &mut self,
        peer: PeerKey,
        c: Option<&PeerChannelScheduler>,
        b: Bin,
        t: Time,
        pri: PeerPriority,
        fate: seed_log::SendFate,
        bytes: u64,
        now: Time,
    ) {
        if self.seed_log.is_none() {
            return;
        }
        let how = if pri == PeerPriority::High {
            seed_log::SendHow::Push
        } else {
            seed_log::SendHow::Answer
        };
        let share = bytes / b.base_length().max(1);
        let (mut x, r) = b.base();
        while x <= r {
            let st = c.map(|c| self.send_state(c, x)).unwrap_or_default();
            let stream = self.bin_stream(x);
            if let Some(l) = self.seed_log.as_mut() {
                l.ended(peer, stream, x, how, t, fate, share, st, now);
            }
            x += 2;
        }
    }

    /// With the seed log on, a send of chunk `x` to `c`'s peer that its
    /// full queue refused at `now`.
    pub(crate) fn seed_refused(
        &mut self,
        c: &PeerChannelScheduler,
        x: Bin,
        pri: PeerPriority,
        now: Time,
    ) {
        if self.seed_log.is_none() {
            return;
        }
        let how = if pri == PeerPriority::High {
            seed_log::SendHow::Push
        } else {
            seed_log::SendHow::Answer
        };
        let st = self.send_state(c, x);
        let stream = self.bin_stream(x);
        if let Some(l) = self.seed_log.as_mut() {
            l.refused(c.peer, stream, x, how, st, now);
        }
    }

    /// The first base bin of the [`HISTORY_WINDOWS`] windows ending at
    /// `max`.
    fn history_start(&self, max: Bin) -> Bin {
        let span = HISTORY_WINDOWS
            .saturating_mul(self.window)
            .saturating_sub(1);
        Bin(max.base_offset().saturating_sub(span).saturating_mul(2))
    }

    /// Records when `b` (widened to its signature unit) was first seen,
    /// keeping only recent bins: older ones are ignored and a new maximum
    /// prunes behind it.
    fn set_bin_time(&mut self, b: Bin, t: Time) {
        let b = self.unit_of(b);
        let br = b.base_right();
        if br > self.bin_times_max || self.bin_times_max == Bin::NONE {
            self.bin_times_max = br;
            let lo = self.history_start(br);
            self.bin_times.prune(lo);
        } else if br < self.history_start(self.bin_times_max) {
            return;
        }
        self.bin_times.set(b, t);
    }

    fn bin_time(&self, b: Bin) -> Time {
        self.bin_times.get(b).map_or(Time::EPOCH, |(_, t)| t)
    }

    /// The signed unit of the chunk or bin `b`.
    fn unit_of(&self, b: Bin) -> Bin {
        if b.layer() < self.signature_layer {
            b.layer_shift(self.signature_layer)
        } else {
            b
        }
    }

    /// How many streams `peer` is our open parent of.
    fn streams_from(&self, peer: PeerKey) -> usize {
        self.push.as_ref().map_or(0, |p| {
            p.subs
                .iter()
                .filter(|sub| sub.open.is_some_and(|o| o.peer == peer))
                .count()
        })
    }

    /// The queue answers go to: a hybrid swarm's wait for its pushes
    /// ([`crate::swarm_controller::legacy::answer_gate`]).
    fn answer_priority(&self) -> PeerPriority {
        if self.push.is_some() {
            PeerPriority::Scavenger
        } else {
            PeerPriority::Low
        }
    }

    /// Reports `bin`, queued for `peer`, dropped unwritten
    /// ([`TapKind::DataDropped`]), and counts an answer's.
    fn drop_data(&mut self, peer: PeerKey, bin: Bin, push: bool) {
        if !push {
            self.answers_dropped = self.answers_dropped.saturating_add(1);
        }
        self.tap
            .emit(self.key, Some(peer), || TapKind::DataDropped { bin, push });
    }

    /// Counts the chunks of `b`, written to a peer at `pri` at `now`, and
    /// how long they waited since `queued` (the entry's time).
    fn count_sent(&mut self, b: Bin, pri: PeerPriority, queued: Time, now: Time) {
        let n = b.base_length();
        self.chunks_sent = self.chunks_sent.saturating_add(n);
        if pri == PeerPriority::High {
            self.pushed_chunks = self.pushed_chunks.saturating_add(n);
            // Only hybrid pushes carry the time they were queued.
            if self.push.is_some() {
                self.push_wait.add(now - queued);
            }
        } else {
            self.answer_wait.add(now - queued);
        }
        let (mut x, r) = b.base();
        while x <= r {
            if self.sent_bins.empty_at(x) {
                self.distinct_chunks_sent = self.distinct_chunks_sent.saturating_add(1);
            }
            x += 2;
        }
        self.sent_bins.set(b);
    }

    fn set_stream_source(&mut self, stream: Stream, channel: PeerKey, b: Bin) {
        if let Some(s) = self.streams.get_mut(usize::from(stream)) {
            if s.source.is_none() {
                self.stream_sources += 1;
            }
            s.source = Some(StreamSubscription {
                start_bin: b,
                channel,
                extra: false,
                since: Time::EPOCH,
            });
        }
    }

    /// Leaves chunk `b` to its stream's source, unless we have it or it was
    /// requested from another channel.
    fn leave_to_source(&mut self, b: Bin) {
        if self.request_bins.empty_at(b) {
            self.request_bins.set(b);
            self.source_bins.set(b);
        }
    }

    fn reset_stream_source(&mut self, stream: Stream) {
        if let Some(s) = self.streams.get_mut(usize::from(stream))
            && s.source.take().is_some()
        {
            self.stream_sources -= 1;
        }
    }

    /// True if chunk bin `b` is in the backlog.
    fn in_backlog(&self, b: Bin) -> bool {
        self.backlog
            .is_some_and(|bl| b.base_left() >= bl.from && b.base_left() < bl.to)
    }

    /// The have map without the backlog and data-less chunks: what the
    /// HAVEs we send cover.
    fn announced(&self) -> Map {
        let mut m = self.announce_bins.clone();
        if !self.unannounced.is_empty() {
            let all = self.unannounced.root_bin();
            crate::swarm_controller::legacy::bin_range::subtract_filled(
                &mut m,
                &self.unannounced,
                all,
            );
        }
        m
    }

    fn check_stream(&self, s: Stream) -> Result<(), ControlError> {
        if s < self.stream_count {
            Ok(())
        } else {
            Err(ControlError::InvalidStream(s))
        }
    }
}

/// The messages a channel sends besides HAVE/CANCEL/REQUEST/DATA,
/// deduplicated so they are bounded: the handshake, restart and ask for
/// reports are flags, only the latest pong is kept, and a stream keeps only
/// its latest message per direction (a later message supersedes an earlier
/// one; their order across streams is first-queued).
#[derive(Debug, Default)]
struct ExtraMessages {
    handshake: bool,
    restart: bool,
    /// An empty ANNOUNCE: an adaptive seed asks for the peer's reports.
    ask: bool,
    pong: Option<u64>,
    /// Bound: two entries per stream.
    order: std::collections::VecDeque<(bool, Stream)>,
    pending: std::collections::BTreeMap<(bool, Stream), StreamMessage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamMessage {
    Request(Bin),
    Cancel,
    Open(Bin),
    Close,
}

impl StreamMessage {
    /// True for the messages we send as a stream's requester, false for
    /// those we send as its provider.
    fn requester(self) -> bool {
        matches!(self, StreamMessage::Request(_) | StreamMessage::Cancel)
    }
}

impl ExtraMessages {
    fn push_stream(&mut self, stream: Stream, m: StreamMessage) {
        let k = (m.requester(), stream);
        if self.pending.insert(k, m).is_none() {
            self.order.push_back(k);
        }
    }

    fn len(&self) -> usize {
        usize::from(self.handshake)
            + usize::from(self.restart)
            + usize::from(self.ask)
            + usize::from(self.pong.is_some())
            + self.pending.len()
    }
}

/// One channel's scheduler: what we request from, announce to and push to
/// one peer.
#[derive(Debug)]
pub(crate) struct PeerChannelScheduler {
    pub(crate) peer: PeerKey,
    /// The peer's id, by which reports name it: `None` if the driver gave
    /// none, or one longer than [`MAX_PEER_ID`].
    id: Option<Vec<u8>>,

    choked: bool,
    /// When we requested each bin. Bound: requested bins, pruned behind the
    /// store's read position.
    request_times: TimeSet,
    /// How long the peer takes to answer our requests.
    answer_time: AnswerTime,

    /// Bins to send HAVEs for. Bound: our window.
    have_bins: Map,
    /// `have_bins` go in the next frame, whatever else it carries: one of
    /// them goes at once, or the tick came since they waited.
    haves_due: bool,
    /// When the HAVEs waiting in `have_bins` began to (`NIL` while none
    /// waits), for the hold ([`HAVE_HOLD`]).
    haves_since: Time,
    /// Bins to send CANCELs for. Bound: timed out requests and chunks
    /// released from the peer as a parent, within the window.
    cancel_bins: Map,
    /// Request deadlines. Bound: [`max_pending_requests`].
    request_bins: BinQueue,
    /// Bins this peer failed to deliver (a request timed out, its data was
    /// invalid, or we gave up on its push), left to the other channels
    /// until `backoff_until`. Bound: those bins in the window.
    backoff_bins: Map,
    backoff_until: Time,
    /// Per stream we wait on the peer for, the latest bin we requested,
    /// or the bin of its STREAM_OPEN if that is later; else `NONE`. Bound:
    /// one per stream.
    request_streams: Vec<Bin>,
    /// What we last sent for each stream. Bound: one per stream.
    open_race: Vec<OpenRace>,
    extra: ExtraMessages,

    enqueue_now: bool,
    peer_live_window: Bin,
    pub(crate) peer_max_have_bin: Bin,
    /// The bins the peer claims to have. Bound: [`HISTORY_WINDOWS`]
    /// windows before `peer_max_have_bin`.
    pub(crate) peer_have_bins: Map,
    /// Those and the bins this channel sent the peer, the integrity a push
    /// goes against: the link is reliable and ordered, so the peer has
    /// verified what came before by the time a DATA arrives, where its
    /// HAVEs come a tick or a round trip later. Answers go against its
    /// HAVEs alone, so a chunk it skipped or couldn't verify comes again
    /// with all its integrity. Bound: [`HISTORY_WINDOWS`] windows before
    /// the latest of them.
    known_bins: Map,

    /// The request window.
    pub(crate) controller: Ledbat,

    next_restart_time: Time,
    pub(crate) handshake_received: bool,

    next_ping_time: Time,
    /// The nonce of the outstanding ping, 0 if none.
    ping_nonce: u64,
    /// Until then a hybrid frame's HAVEs go to the peer at once.
    eager_haves_until: Time,
    /// The pace we ask of the peer's HAVEs to us, and the one it last
    /// heard from us (prompt until we said otherwise): a HAVE_PACE goes
    /// while they differ, in a frame that carries something else.
    pub(crate) pace_out: HavePace,
    pace_told: HavePace,
    /// The pace the peer asked of our HAVEs to it.
    pub(crate) pace_in: HavePace,
    /// The first chunk we sent the peer since it last announced one or
    /// sent one valid ([`push::SILENT`]); `NIL` while none went ...
    pub(crate) quiet_since: Time,
    /// ... and the first chunk we asked it for since it last sent one
    /// valid, whatever it announced, and the requests to it that timed out
    /// since.
    pub(crate) asked_since: Time,
    /// When the channel opened: a chunk the peer held before, its HAVEs
    /// announce as a backlog, not as it arrives ([`LagForecast`]).
    opened: Time,
    pub(crate) unanswered: u32,
    /// With PUSH_READs on, a push was written to the peer.
    pub(crate) pushed_to: bool,
    /// With the request log on, when a HAVE first announced each chunk
    /// the peer holds ([`log::RequestChannel::announced`]). Bound: pruned
    /// behind the store's window at GC.
    announced: BTreeMap<Bin, Time>,
    /// With the held log on, when our latest request to the peer for each
    /// chunk timed out, for the held log's late answers
    /// ([`log::HeldHow::Answer`]). Bound: pruned behind the store's
    /// window at GC.
    expired: BTreeMap<Bin, Time>,

    /// Scratch for `write1`. Bound: one frame of requests plus a request
    /// group per lane (live and backlog), and [`CANDIDATE_CAPACITY`]
    /// between rounds.
    candidate_bins: Vec<Bin>,

    /// The hybrid's view of the peer as a parent, with
    /// [`PushMode::Hybrid`] only.
    push: Option<PushChannel>,
}

impl PeerChannelScheduler {
    /// A new channel; its first write is our handshake.
    fn new(peer: PeerKey, id: &[u8], s: &SwarmState, now: Time) -> PeerChannelScheduler {
        let streams = usize::from(s.stream_count);
        PeerChannelScheduler {
            peer,
            id: (1..=MAX_PEER_ID).contains(&id.len()).then(|| id.to_vec()),
            choked: false,
            request_times: TimeSet::default(),
            answer_time: AnswerTime::default(),
            have_bins: s.announced(),
            haves_due: false,
            haves_since: Time::NIL,
            cancel_bins: Map::new(),
            request_bins: BinQueue::default(),
            backoff_bins: Map::new(),
            backoff_until: Time::EPOCH,
            request_streams: vec![Bin::NONE; streams],
            open_race: vec![OpenRace::None; streams],
            extra: ExtraMessages {
                handshake: true,
                ..Default::default()
            },
            enqueue_now: false,
            peer_live_window: Bin(0),
            peer_max_have_bin: Bin(0),
            peer_have_bins: Map::new(),
            known_bins: Map::new(),
            controller: Self::new_controller(s),
            next_restart_time: now + SCHEDULER_RESTART_COOLDOWN,
            handshake_received: false,
            opened: now,
            announced: BTreeMap::new(),
            expired: BTreeMap::new(),
            next_ping_time: Time::EPOCH,
            ping_nonce: 0,
            eager_haves_until: now + EAGER_HAVES_AFTER_OPEN,
            pace_out: HavePace::Prompt,
            pace_told: HavePace::Prompt,
            pace_in: HavePace::Prompt,
            quiet_since: Time::NIL,
            asked_since: Time::NIL,
            unanswered: 0,
            pushed_to: false,
            candidate_bins: Vec::new(),
            push: s.push.as_ref().map(|_| PushChannel::new(streams)),
        }
    }

    /// A fresh request window.
    fn new_controller(s: &SwarmState) -> Ledbat {
        let mut c = Ledbat::new();
        // The hybrid's pushes share the peer's uplink with the answers to
        // our requests (`<Ledbat as RequestController>::on_round`).
        if s.push.is_some() {
            c.set_floor_on_min(true);
        }
        c
    }

    /// Forgets the old stream after a swarm reset (a new epoch).
    fn reset(&mut self, s: &SwarmState, now: Time) {
        let streams = usize::from(s.stream_count);
        self.request_times = TimeSet::default();
        self.have_bins = Map::new();
        self.haves_due = false;
        self.cancel_bins = Map::new();
        self.request_bins = BinQueue::default();
        self.backoff_bins = Map::new();
        // NONE: no request is open, so a later STREAM_CLOSE releases
        // nothing.
        self.request_streams = vec![Bin::NONE; streams];
        self.open_race = vec![OpenRace::None; streams];
        self.extra = ExtraMessages {
            handshake: true,
            ..Default::default()
        };
        self.peer_have_bins = Map::new();
        self.known_bins = Map::new();
        self.announced.clear();
        self.expired.clear();
        // The new stream starts at bin 0: requests must not wait for it to
        // pass the old stream's position.
        self.peer_max_have_bin = Bin(0);
        self.controller = Self::new_controller(s);
        self.next_restart_time = now + SCHEDULER_RESTART_COOLDOWN;
        self.handshake_received = false;
        if self.push.is_some() {
            self.push = Some(PushChannel::new(streams));
        }
    }

    /// Queues a RESTART if the peer's handshake is overdue.
    fn try_restart(&mut self, s: &SwarmState, now: Time, q: &mut impl PeerTaskQueue) {
        if !self.handshake_received && now > self.next_restart_time {
            self.next_restart_time = now + SCHEDULER_RESTART_COOLDOWN;
            self.extra.restart = true;
            q.enqueue(self.peer, s.key);
        }
    }

    /// Times out the requests whose deadline passed. Returns true if any
    /// chunk we still lack timed out.
    ///
    /// Timed out bins skip this channel's request rounds for
    /// [`REQUEST_BACKOFF`] and the caller queues every channel, so a peer
    /// that announces bins and never sends them can't keep them from
    /// everyone.
    ///
    /// A request whose chunk arrived from elsewhere (a push, or another
    /// channel after invalid data) while this peer never answered leaves the
    /// flight here without a loss signal (answers unset their request time).
    /// Otherwise it would stay in flight for good, and at a window of 2
    /// chunks two of them stop the channel from requesting.
    fn time_out_requests(
        &mut self,
        s: &mut SwarmState,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) -> bool {
        let mut n: u64 = 0;
        let mut settled: u64 = 0;
        while let Some((b, deadline)) = self.request_bins.pop_le_at(now) {
            let mut it = s.have_bins.iterate_empty_at(b);
            while let Some(x) = it.next_base() {
                s.tap.emit(s.key, Some(self.peer), || {
                    let requested = self.request_times.get(x).map_or(Time::EPOCH, |(_, t)| t);
                    TapKind::RequestTimeout {
                        bin: x,
                        requested,
                        timeout: deadline - requested,
                    }
                });
                if s.held_log.is_some() {
                    self.expired.insert(x, now);
                }
                s.request_bins.reset(x);
                self.request_times.unset(x);
                self.cancel_bins.set(x);
                self.backoff_bins.set(x);
                self.unanswered = self.unanswered.saturating_add(1);
                n += 1;
                if let Some(l) = s.request_log.as_mut() {
                    l.ended(self.peer, x, log::RequestEnd::Expired, now);
                }
            }
            // Requests are single chunks; anything left with a request
            // time arrived from elsewhere unanswered.
            let (mut x, r) = b.base();
            while x <= r {
                if self.request_times.get(x).is_some_and(|(tb, _)| tb == x) {
                    self.request_times.unset(x);
                    settled += 1;
                }
                if let Some(l) = s.request_log.as_mut() {
                    l.ended(self.peer, x, log::RequestEnd::Elsewhere, now);
                }
                x += 2;
            }
        }
        if settled > 0 {
            let size = (settled as i64).saturating_mul(s.chunk_size as i64);
            self.controller.on_settled(now, size);
        }
        if n > 0 {
            s.requests_timed_out = s.requests_timed_out.saturating_add(n);
            self.backoff_until = now + REQUEST_BACKOFF;
            let size = (n as i64).saturating_mul(s.chunk_size as i64);
            self.controller.on_timed_out(now, size);
            q.enqueue(self.peer, s.key);
        }
        n > 0
    }

    /// Whether a request round may ask the peer for chunk `b`: not while
    /// the peer is backed off it ([`REQUEST_BACKOFF`]), and not while a
    /// request for it is out to the peer. The channel keeps one request
    /// time per chunk, which the first answer, settle or time out clears,
    /// so a second request's bytes would never leave the flight, and a
    /// flight that never drains stops the channel. The swarm's requested
    /// bins don't rule it out: invalid data releases a chunk, and so does
    /// another channel's deadline, while it is still asked of this one.
    fn may_ask(&self, b: Bin) -> bool {
        !self.backoff_bins.filled_at(b) && self.request_times.get(b).is_none()
    }

    /// Releases the channel's outstanding requests to the other channels.
    fn clear_requests(&mut self, s: &mut SwarmState) {
        while let Some(b) = self.request_bins.pop_le(Time::MAX) {
            let mut it = s.have_bins.iterate_empty_at(b);
            while let Some(x) = it.next_base() {
                s.request_bins.reset(x);
            }
        }
    }

    /// Ends our subscription to `stream` from this peer. If the peer is the
    /// stream's source, the bins left to it that we lack go back to pull;
    /// chunks requested from other channels stay theirs. The walk covers
    /// only the bins left to sources from the store's window, so it costs
    /// at most a window.
    fn close_stream(&mut self, s: &mut SwarmState, stream: Stream, window_start: Bin) {
        let Some(r) = self.request_streams.get_mut(usize::from(stream)) else {
            return;
        };
        if r.is_none() {
            return;
        }
        *r = Bin::NONE;
        let is_source = s
            .streams
            .get(usize::from(stream))
            .and_then(|st| st.source)
            .is_some_and(|src| src.channel == self.peer);
        if !is_source {
            return;
        }
        let mut cur = Cursor::filled_at(s.source_bins.root_bin());
        let mut next = cur.next_base_after(&s.source_bins, window_start);
        while let Some(x) = next {
            if s.bin_stream(x) == stream {
                s.source_bins.reset(x);
                if s.have_bins.empty_at(x) {
                    s.request_bins.reset(x);
                }
            }
            next = cur.next_base(&s.source_bins);
        }
        s.reset_stream_source(stream);
    }

    /// Queues a STREAM_REQUEST for `stream` from `b`.
    fn add_stream_request(&mut self, stream: Stream, b: Bin) {
        if let Some(r) = self.request_streams.get_mut(usize::from(stream)) {
            *r = b;
        }
        if let Some(o) = self.open_race.get_mut(usize::from(stream)) {
            *o = OpenRace::Requested;
        }
        self.extra.push_stream(stream, StreamMessage::Request(b));
    }

    /// We are cancelling `stream`: a request for it counts as cancelled.
    pub(crate) fn cancel_open_race(&mut self, stream: Stream) {
        if let Some(o) = self.open_race.get_mut(usize::from(stream))
            && *o == OpenRace::Requested
        {
            *o = OpenRace::Cancelled;
        }
    }

    /// Queues a STREAM_CANCEL for `stream` and releases what it was
    /// expected to push.
    fn add_stream_cancel(&mut self, s: &mut SwarmState, stream: Stream, window_start: Bin) {
        self.cancel_open_race(stream);
        self.close_stream(s, stream, window_start);
        self.extra.push_stream(stream, StreamMessage::Cancel);
    }

    /// Subscribes the peer to `stream` from `b` (or our tail) and queues
    /// pushes of what we have of it, each once. In hybrid mode the pushes
    /// carry the time they were queued (to drop stale ones): a push still
    /// queued stays, unless it has gone stale; then it is queued afresh, and
    /// its bin and old time returned for the stale drop. `extra` marks a
    /// subscription beyond our interior stream.
    #[allow(clippy::too_many_arguments)]
    fn add_stream_open(
        &mut self,
        s: &mut SwarmState,
        stream: Stream,
        b: Bin,
        tail: Bin,
        extra: bool,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) -> Vec<(Bin, Time)> {
        // Without a read offset the tail is `NONE`. The stream then starts
        // where it was asked for, but at most a window behind the newest
        // chunk we have: that bounds the walk below to a window.
        let lo = if tail.is_none() {
            Bin(s.have_bin_max.0.saturating_sub(s.live_window.0))
        } else {
            tail
        };
        let b = if b < lo { lo } else { b };
        let queued = if s.push.is_some() { now } else { Time::EPOCH };
        let mut replaced = Vec::new();
        let Some(st) = s.streams.get_mut(usize::from(stream)) else {
            return replaced;
        };
        // A peer already subscribed from `b` or earlier had those bins
        // queued when it subscribed or as they arrived, so a repeat only
        // moves its start: it walks nothing and queues nothing.
        let resubscribed = st
            .subscribers
            .iter()
            .any(|sub| sub.channel == self.peer && sub.start_bin <= b);
        st.add_subscriber(self.peer, b, extra, now);
        s.subscribers_changed = true;
        // Its frames back carry the acknowledgements of our pushes.
        self.ask_pace(HavePace::Prompt, s.key, q);
        if !resubscribed && !b.is_none() {
            // The stream's chunks are every `stream_count`th: the walk
            // visits only those.
            let stride = u64::from(s.stream_count) * 2;
            let first = stream_bin_offset(stream).0;
            let mut x = b.base_left().0;
            if x % stride != first {
                x = x - x % stride + first;
                if x < b.base_left().0 {
                    x += stride;
                }
            }
            while x <= s.have_bin_max.0 {
                if s.announce_bins.filled_at(Bin(x)) && s.unannounced.empty_at(Bin(x)) {
                    // Pushes are queued by the chunk, so the chunk's own
                    // entry is its only one. A push queued for an earlier
                    // request keeps its place and time: a request doesn't
                    // extend its wait. One gone stale would be dropped
                    // unwritten, so it is as good as not queued.
                    let old = q.data_time(self.peer, s.key, Bin(x), PeerPriority::High);
                    if old.is_none_or(|t| push::is_stale(t, now)) {
                        if let Some(t) = old {
                            q.remove_data(self.peer, s.key, Bin(x), PeerPriority::High);
                            replaced.push((Bin(x), t));
                        }
                        if q.push_data(self.peer, s.key, Bin(x), queued, PeerPriority::High) {
                            if let Some(l) = s.seed_log.as_mut() {
                                l.push_queued(self.peer, Bin(x), queued);
                            }
                        } else {
                            s.tap.emit(s.key, Some(self.peer), || TapKind::DataRefused {
                                bin: Bin(x),
                                push: true,
                            });
                            s.seed_refused(self, Bin(x), PeerPriority::High, now);
                        }
                    }
                }
                x += stride;
            }
        }
        self.extra.push_stream(stream, StreamMessage::Open(b));
        replaced
    }

    /// Unsubscribes the peer from `stream` and tells it so (STREAM_CLOSE).
    /// Unused: the hybrid's admission and shedding queue their STREAM_CLOSE
    /// directly.
    #[allow(dead_code)]
    fn add_stream_close(&mut self, s: &mut SwarmState, stream: Stream) {
        if let Some(st) = s.streams.get_mut(usize::from(stream)) {
            s.subscribers_changed |= st.remove_subscriber(self.peer);
        }
        self.extra.push_stream(stream, StreamMessage::Close);
    }

    /// Writes the extra messages and CANCELs.
    fn write0(&mut self, swarm: &Swarm, cw: &mut MeteredWriter<'_>) -> Result<(), codec::Error> {
        if self.extra.handshake {
            let h = swarm.handshake_options();
            cw.write(&Message::Handshake(h.handshake()))?;
            self.extra.handshake = false;
        }
        if self.extra.restart {
            cw.write(&Message::Restart)?;
            self.extra.restart = false;
        }
        if let Some(nonce) = self.extra.pong {
            cw.write(&Message::Pong(Pong { nonce, delay: 0 }))?;
            self.extra.pong = None;
        }
        if self.extra.ask {
            cw.write(&Message::Announce(Announce::ASK))?;
            self.extra.ask = false;
        }
        while let Some(&k) = self.extra.order.front() {
            if let Some(&m) = self.extra.pending.get(&k) {
                let (_, stream) = k;
                let msg = match m {
                    StreamMessage::Request(bin) => {
                        Message::StreamRequest(StreamRequest { stream, bin })
                    }
                    StreamMessage::Cancel => Message::StreamCancel(StreamCancel { stream }),
                    StreamMessage::Open(bin) => Message::StreamOpen(StreamOpen { stream, bin }),
                    StreamMessage::Close => Message::StreamClose(StreamClose { stream }),
                };
                cw.write(&msg)?;
                self.extra.pending.remove(&k);
            }
            self.extra.order.pop_front();
        }

        write_map_bins(&mut self.cancel_bins, cw, |bin| {
            Message::Cancel(Cancel { bin })
        })?;
        Ok(())
    }

    /// Writes the HAVEs if they are due or `ride` (the frame carries
    /// something else to the peer); otherwise they wait for the tick (see
    /// the [module docs](self)).
    fn write_haves(&mut self, cw: &mut MeteredWriter<'_>, ride: bool) -> Result<(), codec::Error> {
        if !self.haves_due && !ride {
            return Ok(());
        }
        // Those a full frame leaves go in the next.
        self.haves_due = true;
        write_map_bins(&mut self.have_bins, cw, |bin| Message::Have(Have { bin }))?;
        self.haves_due = false;
        self.haves_since = Time::NIL;
        Ok(())
    }

    /// When HAVEs that `write` held go ([`hold`](Self::hold)): `None` if
    /// none wait held.
    fn haves_held(&self, now: Time) -> Option<Time> {
        if self.have_bins.is_empty() || self.haves_due || self.haves_since.is_nil() {
            return None;
        }
        let at = self.haves_since + self.hold();
        (at > now).then_some(at)
    }

    /// How long the channel's HAVEs that would go alone wait:
    /// [`HAVE_LAZY_HOLD`] if the peer asked for lazy HAVEs, else
    /// [`HAVE_HOLD`].
    fn hold(&self) -> Duration {
        match self.pace_in {
            HavePace::Lazy => HAVE_LAZY_HOLD,
            HavePace::Prompt => HAVE_HOLD,
        }
    }

    /// Whether the peer's lazy pace keeps our HAVEs past the tick: until
    /// the first of them waited [`HAVE_LAZY_HOLD`], outside the eager
    /// windows, at a non-seed.
    fn lazy_holds(&self, s: &SwarmState, now: Time) -> bool {
        self.pace_in == HavePace::Lazy
            && !haves_go_alone(
                s.is_seed,
                now < self.eager_haves_until,
                self.haves_since,
                now,
                HAVE_LAZY_HOLD,
            )
    }

    /// Asks `pace` of the peer's HAVEs: the HAVE_PACE goes with the next
    /// frame to it, which the peer is queued for.
    pub(crate) fn ask_pace(&mut self, pace: HavePace, key: SwarmKey, q: &mut impl PeerTaskQueue) {
        if self.pace_out != pace {
            self.pace_out = pace;
            q.enqueue(self.peer, key);
        }
    }

    /// Writes a HAVE_PACE if the pace we ask isn't the one the peer last
    /// heard, and only if the frame carries something else to the peer
    /// (`ride`): the pace never costs a frame of its own.
    fn write_pace(&mut self, cw: &mut MeteredWriter<'_>, ride: bool) -> Result<(), codec::Error> {
        if !ride || self.pace_out == self.pace_told {
            return Ok(());
        }
        cw.write(&Message::HavePace(self.pace_out))?;
        self.pace_told = self.pace_out;
        Ok(())
    }

    /// Whether a PUSH_READ waits to go to the peer.
    fn reads_waiting(&mut self) -> bool {
        self.push_reads().is_some_and(|r| r.read.is_waiting())
    }

    /// Whether it goes in a frame of its own.
    fn reads_due(&mut self) -> bool {
        self.push_reads().is_some_and(|r| r.read.is_due())
    }

    /// Writes the PUSH_READ waiting if it is due or `ride` (the frame
    /// carries something else to the peer).
    fn write_reads(&mut self, cw: &mut MeteredWriter<'_>, ride: bool) -> Result<(), codec::Error> {
        let Some(r) = self.push_reads() else {
            return Ok(());
        };
        if let Some(m) = r.read.message(ride) {
            cw.write(&Message::PushRead(m))?;
            r.read.wrote();
        }
        Ok(())
    }

    /// The channel's PUSH_READ state, if it has any.
    fn push_reads(&mut self) -> Option<&mut PushReads> {
        self.push.as_mut().and_then(PushChannel::reads_made)
    }

    /// The first bin worth requesting from the peer: the start of its live
    /// window, as its newest HAVE implies, moved on by the chunks the
    /// stream adds before a request sent now is answered.
    ///
    /// The floor is independent of our own position. A request for a chunk
    /// the peer has evicted by the time it arrives is never answered: it
    /// times out as a loss (the window drops to its minimum) and the chunk
    /// is asked for first again, so a channel that asked behind the peer's
    /// window would never catch up.
    ///
    /// The lead is the stream rate (`rate`, chunks per second) times the
    /// request timeout plus two ticks (the HAVE and the request may each
    /// wait for one), plus one signature unit (chunks are announced a
    /// signature unit at a time), and at most half the peer's window.
    fn request_floor(&self, s: &SwarmState, rate: u64) -> Bin {
        let window = self.peer_live_window.0 / 2;
        let head = self.peer_max_have_bin.base_offset().saturating_add(1);
        if self.peer_max_have_bin.is_none() || head <= window {
            return Bin(0);
        }
        let wait = (self.controller.answer_delay() + TICK_INTERVAL * 2)
            .as_nanos()
            .max(0) as u128;
        let lead = u128::from(rate) * wait / Duration::SECOND.as_nanos() as u128;
        let lead = u64::try_from(lead)
            .unwrap_or(u64::MAX)
            .saturating_add(1 << s.signature_layer)
            .min(window / 2);
        Bin(head
            .saturating_add(lead)
            .saturating_sub(window)
            .saturating_mul(2))
    }

    /// Writes requests: as many as the request window, the frame and
    /// [`max_pending_requests`] allow, from [`Self::request_floor`] on, by
    /// request group, leaving the chunks another channel is expected to
    /// deliver sooner to it ([`crate::swarm_controller::legacy::route`]). Updates the channel's
    /// [`Route`].
    ///
    /// With a backlog, live chunks come first and never from below it; the
    /// room they leave goes to the backlog's chunks, oldest group first,
    /// none left to another channel: they are all announced already.
    fn write1(
        &mut self,
        s: &mut SwarmState,
        now: Time,
        cw: &mut MeteredWriter<'_>,
    ) -> Result<(), codec::Error> {
        if self.choked {
            if let Some(r) = s.route.get_mut(&self.peer) {
                r.room = None;
            }
            return Ok(());
        }

        let rate = s.peer_have_chunk_rate.rate(Duration::SECOND, now);
        let mut min = self.request_floor(s, rate);
        // Until the first chunk sets the read position, request nothing
        // before the peer's newest chunk: a low latency reader starts there.
        if !s.first_chunk_set && self.peer_max_have_bin > min {
            min = self.peer_max_have_bin;
        }

        self.candidate_bins.clear();

        let chunk = s.chunk_size.max(1) as i64;
        self.controller
            .on_round(now, rate.saturating_mul(s.chunk_size as u64), chunk);
        let timeout = now + self.controller.request_timeout();
        let (cap, in_flight) = (self.controller.in_flight_cap(), self.controller.in_flight());
        let horizon = FLIGHT_HORIZON.as_nanos() as f64 / 1e9;
        let took = s.taken_in.rate(Duration::SECOND, now) as f64 * horizon;
        let swarm_cap = (took as i64).max(FLIGHT_FLOOR);
        let window = (swarm_cap - s.flight_others).min(cap);
        let budget = (window - in_flight).max(0) / chunk;
        let room = max_pending_requests(s.window).saturating_sub(self.request_bins.len());
        // A request is at least `MIN_REQUEST_LEN` bytes: no more than this
        // many fit the frame.
        let fit = cw.available() / MIN_REQUEST_LEN;
        let n = usize::try_from(budget)
            .unwrap_or(usize::MAX)
            .min(room)
            .min(fit);
        if n == 0 {
            if let Some(r) = s.route.get_mut(&self.peer) {
                r.room = None;
            }
            return Ok(());
        }
        if now >= self.backoff_until && !self.backoff_bins.is_empty() {
            let root = self.backoff_bins.root_bin();
            self.backoff_bins.reset(root);
        }

        // Collect candidates up to the end of the request group of the
        // `n`th: this node's order within a group needs the whole group.
        let mut it = IntersectionIter::new(
            s.request_bins
                .iterate_empty_at(self.peer_have_bins.root_bin()),
            self.peer_have_bins.iterate_filled(),
        );
        let mine = self
            .answer_time
            .mean()
            .unwrap_or_else(|| self.controller.request_timeout());
        let peer = self.peer;
        // A channel expected to deliver sooner, with window room, takes
        // the chunk, its peer's announcement predicted if it hasn't come.
        let yields = |b: Bin| {
            let stream = usize::from(s.bin_stream(b));
            let first = match s.bin_time(b) {
                Time::EPOCH => now,
                t => t,
            };
            let own = now + mine;
            s.route.iter().any(|(&who, r)| {
                who != peer
                    && r.room.is_some_and(|t| now - t <= ROOM_FRESH)
                    && r.lags
                        .get(stream)
                        .copied()
                        .flatten()
                        .is_some_and(|(mean, horizon)| {
                            now <= first + horizon.min(push::DEADLINE_MAX) + PREDICT_SLACK
                                && (first + mean).max(now) + r.answer + ROUTE_MARGIN < own
                        })
            })
        };
        let live_min = s.backlog.map_or(min, |bl| min.max(bl.to));
        let mut next = it.next_after(live_min);
        'walk: while let Some(x) = next {
            let (mut b, br) = x.base();
            while b <= br {
                if self.may_ask(b) && !yields(b) {
                    let v = &self.candidate_bins;
                    let open = v.len() < n
                        || v.get(n - 1)
                            .is_some_and(|&nth| request_group(nth) == request_group(b));
                    if !open {
                        break 'walk;
                    }
                    self.candidate_bins.push(b);
                }
                b += 2;
            }
            next = it.next();
        }

        // Every node that hears of a chunk from the same peer at the same
        // time would ask that peer for the same chunks in the same order;
        // a peer that can't send to all of them then spends its upload on
        // copies of a few chunks, and nobody has anything to relay. In a
        // node's own order within each group, they ask for different ones.
        if self.candidate_bins.len() > n {
            let order = &s.request_order;
            self.candidate_bins
                .sort_unstable_by_key(|&b| request_key(order, b));
        }
        if let Some(bl) = s.backlog.filter(|bl| bl.pending) {
            self.backlog_candidates(s, bl, min, n);
        }

        let size = (s.chunk_size as i64).max(1);
        let mut requested = 0u64;
        let mut written = Ok(());
        for &b in self.candidate_bins.iter().take(n) {
            if let Err(e) = cw.write(&Message::Request(Request {
                bin: b,
                timestamp: now,
            })) {
                written = Err(e);
                break;
            }
            s.request_bins.set(b);
            if s.held_log.is_some() {
                s.held_marks.entry(b).or_default().ask(self.peer, now);
            }
            if s.request_log.is_some() {
                s.requests_sent.push((b, timeout - now));
            }
            self.request_times.set(b, now);
            self.request_bins.push(b, timeout);
            if self.asked_since.is_nil() {
                self.asked_since = now;
            }
            self.controller
                .on_sent(now, (b.base_length() as i64).saturating_mul(size));
            requested += 1;
        }
        let r = s.route.entry(self.peer).or_default();
        r.answer = mine;
        r.room = ((requested as usize) < n).then_some(now);
        r.lags.clear();
        if let Some(pc) = self.push.as_ref() {
            pc.fresh_lags(now, &mut r.lags);
        }
        if requested > 0 {
            let candidates = self.candidate_bins.len() as u64;
            s.tap.emit(s.key, Some(self.peer), || {
                TapKind::RequestRound(RequestRound {
                    floor: min,
                    cap: cap.max(0) as u64,
                    in_flight: in_flight.max(0) as u64,
                    room: room as u64,
                    fit: fit as u64,
                    candidates,
                    requested,
                })
            });
        }
        written?;
        self.candidate_bins.clear();
        self.candidate_bins.shrink_to(CANDIDATE_CAPACITY);
        Ok(())
    }
}

impl PeerChannelScheduler {
    /// Adds the backlog's candidates to the live ones while they number
    /// fewer than `n`: up to the end of the request group of the `n`th, in
    /// this node's order within a group, from `min` (the request floor).
    fn backlog_candidates(&mut self, s: &SwarmState, bl: Backlog, min: Bin, n: usize) {
        let live = self.candidate_bins.len();
        if live >= n {
            return;
        }
        let k = n - live;
        let mut it = IntersectionIter::new(
            s.request_bins
                .iterate_empty_at(self.peer_have_bins.root_bin()),
            self.peer_have_bins.iterate_filled(),
        );
        let mut next = it.next_after(min.max(bl.from));
        'walk: while let Some(x) = next {
            let (mut b, br) = x.base();
            while b <= br {
                if b >= bl.to {
                    break 'walk;
                }
                if self.may_ask(b) {
                    let v = self.candidate_bins.get(live..).unwrap_or_default();
                    let open = v.len() < k
                        || v.get(k - 1)
                            .is_some_and(|&kth| request_group(kth) == request_group(b));
                    if !open {
                        break 'walk;
                    }
                    self.candidate_bins.push(b);
                }
                b += 2;
            }
            next = it.next();
        }
        if let Some(v) = self.candidate_bins.get_mut(live..)
            && v.len() > k
        {
            let order = &s.request_order;
            v.sort_unstable_by_key(|&b| request_key(order, b));
        }
    }
}

/// Writes one message per maximal filled bin of `m`; on a full frame
/// the bins written are cleared and the rest stay.
fn write_map_bins(
    m: &mut Map,
    cw: &mut MeteredWriter<'_>,
    f: impl Fn(Bin) -> Message<'static>,
) -> Result<(), codec::Error> {
    if m.is_empty() {
        return Ok(());
    }
    let mut failed = None;
    for b in m.iterate_filled() {
        if let Err(e) = cw.write(&f(b)) {
            failed = Some((b, e));
            break;
        }
    }
    if let Some((b, e)) = failed {
        m.reset_before(b);
        return Err(e);
    }
    let root = m.root_bin();
    m.reset(root);
    Ok(())
}

/// How long a non-seed's HAVEs wait for something to ride with before they
/// go in a frame of their own, to a peer that asked for prompt ones (see
/// the [module docs](self)): long enough to gather the HAVEs a viewer
/// would trade with each neighbour as chunks arrive into one frame per
/// hold, short against what their timing decides. Every prompt
/// neighbour's announcements wait it alike, so the lags a switch compares
/// move together, and a peer pulling from us gets them at once
/// ([`EAGER_HAVES_AFTER_REQUEST`]).
pub(crate) const HAVE_HOLD: Duration = Duration::from_millis(80);

/// How long they wait to a peer that asked for lazy ones: it reads no
/// timing from them, only that they come. Until our prompt ask reaches a
/// peer we began to push to, its HAVEs of our first pushes come at this
/// pace, and a seed wants a holder's HAVE of a push within
/// [`push::seed::ANNOUNCE_TIMEOUT`]; well inside a candidate's freshness
/// and a peer's silence ([`push::SILENT`]) too.
pub(crate) const HAVE_LAZY_HOLD: Duration = Duration::from_millis(500);

/// Whether an unqueued node's HAVEs go in a frame of their own: always at
/// a seed or while the channel is eager, else once the first of them waited
/// `hold`.
fn haves_go_alone(seed: bool, eager: bool, since: Time, now: Time, hold: Duration) -> bool {
    seed || eager || since.is_nil() || now - since >= hold
}

/// A swarm's scheduler: the shared state and a channel scheduler per peer.
#[derive(Debug)]
pub(crate) struct PeerSwarmScheduler {
    pub(crate) s: SwarmState,
    /// Keyed by peer: one channel per peer and swarm.
    pub(crate) channels: IndexMap<PeerKey, PeerChannelScheduler>,
}

/// Fisher-Yates with a seeded rng.
fn shuffle<T>(v: &mut [T], rng: &mut DetRng) {
    use rand_core::Rng;
    for i in (1..v.len()).rev() {
        let j = (rng.next_u64() % (i as u64 + 1)) as usize;
        v.swap(i, j);
    }
}

fn rand_millis(rng: &mut DetRng, n: u64) -> Duration {
    use rand_core::Rng;
    Duration::from_millis((rng.next_u64() % n) as i64)
}

impl PeerSwarmScheduler {
    /// A scheduler for `swarm`; `rng` draws the request order and the timer
    /// phases.
    pub(crate) fn new(
        swarm: &Swarm,
        key: SwarmKey,
        rng: &mut DetRng,
        now: Time,
    ) -> PeerSwarmScheduler {
        let o = swarm.options();
        let signature_layer = if o.integrity.protection_method == ProtectionMethod::MERKLE_TREE {
            u64::from(o.chunks_per_signature.trailing_zeros())
        } else {
            0
        };
        let stream_count = u16::try_from(o.stream_count).unwrap_or(u16::MAX).max(1);
        let have_bins = swarm.store().bins();
        let announce_bins = swarm.store().data_bins();
        let mut request_order: Vec<u8> = (0..REQUEST_GROUP as u8).collect();
        shuffle(&mut request_order, rng);
        let window = o.live_window as u64;

        PeerSwarmScheduler {
            s: SwarmState {
                key,
                stream_count,
                stream_bits: u64::from(stream_count) - 1,
                signature_layer,
                bin_times: TimeSet::default(),
                bin_times_max: Bin::NONE,
                peer_have_chunk_rate: Sma::new(15, Duration::SECOND, now),
                peer_max_have_bin: Bin(0),
                taken_in: Sma::new(5, Duration::SECOND, now),
                flight_others: 0,
                request_bins: have_bins.clone(),
                source_bins: Map::new(),
                have_bins,
                announce_bins,
                have_bin_max: Bin(0),
                wasted_chunks: 0,
                requests_timed_out: 0,
                chunks_sent: 0,
                pushed_chunks: 0,
                answers_queued: 0,
                answers_refused: 0,
                answers_dropped: 0,
                push_wait: WaitHistogram::default(),
                answer_wait: WaitHistogram::default(),
                sent_bins: Map::new(),
                route: BTreeMap::new(),
                distinct_chunks_sent: 0,
                streams: vec![PeerSchedulerStream::default(); usize::from(stream_count)],
                stream_sources: 0,
                chunk_size: o.chunk_size,
                live_window: Bin(window * 2),
                window,
                delivery_mode: o.delivery_mode,
                first_chunk_set: o.scheduling_method == SchedulingMethod::SEED
                    || !swarm.store().is_empty(),
                first_gap: None,
                next_gc_time: now + rand_millis(rng, 5000),
                request_order,
                mode: o.push_mode,
                is_seed: o.scheduling_method == SchedulingMethod::SEED,
                seed: o.seed,
                push: (o.push_mode == PushMode::Hybrid).then(|| {
                    let report_at =
                        now + rand_millis(rng, push::REPORT_INTERVAL.as_millis() as u64);
                    PushState::new(usize::from(stream_count), now, report_at)
                }),
                tap: Tap::default(),
                forecasts: None,
                forecasts_lost: 0,
                held_log: None,
                held_lost: 0,
                held_marks: BTreeMap::new(),
                have_log: None,
                haves_lost: 0,
                request_log: None,
                requests_sent: Vec::new(),
                seed_log: None,
                parent_log: None,
                subscribers_changed: false,
                push_read: false,
                frame: None,
                targets: push::UtilizationTargets::default(),
                backlog: None,
                unannounced: Map::new(),
            },
            channels: IndexMap::default(),
        }
    }

    /// The tick: GC, request timeouts, restarts, the hybrid's parent
    /// checks, and the first read position.
    pub(crate) fn run(&mut self, now: Time, swarm: &mut Swarm, q: &mut impl PeerTaskQueue) {
        if now > self.s.next_gc_time {
            self.s.next_gc_time = now + SCHEDULER_GC_INTERVAL;
            self.gc(swarm, now);
        }

        let mut timed_out = false;
        for c in self.channels.values_mut() {
            timed_out |= c.time_out_requests(&mut self.s, now, q);
            c.try_restart(&self.s, now, q);
            if !c.have_bins.is_empty() && !c.lazy_holds(&self.s, now) {
                c.haves_due = true;
                q.enqueue(c.peer, self.s.key);
            }
        }
        self.run_push(now, q);
        if timed_out {
            for &peer in self.channels.keys() {
                q.enqueue(peer, self.s.key);
            }
        }

        if !self.s.first_chunk_set && !self.s.have_bins.is_empty() {
            self.s.first_chunk_set = true;

            let mut b = Bin(0);
            match self.s.delivery_mode {
                DeliveryMode::BEST_EFFORT => {
                    let half_window = Bin(self.s.live_window.0 / 4 * 2);
                    if half_window < self.s.have_bin_max {
                        b = self.s.have_bin_max - half_window.0;
                    }
                }
                DeliveryMode::LOW_LATENCY => b = self.s.have_bin_max,
                _ => {}
            }
            self.s.request_bins.fill_before(b);
            swarm.set_offset(b);
            if self.s.delivery_mode == DeliveryMode::LOW_LATENCY {
                self.s.first_gap = Some((swarm.store().next(), now));
            }

            for &peer in self.channels.keys() {
                q.enqueue(peer, self.s.key);
            }
        }
        self.settle_first_read(now, swarm, q);
        self.check_backlog(now, swarm);
    }

    /// A low latency read position starts at the newest run of chunks we
    /// stored, but a neighbour may have sent us those from before its own
    /// read position, which it set at a newer chunk that arrived meanwhile
    /// and from which on it fetches. If every neighbour we have did, none
    /// fetches the chunks after our run (an announcement can lie), and the
    /// reader would wait on them until the window passes them. So when the
    /// first chunk missing after the first read position hasn't come in
    /// [`FIRST_GAP_WAIT`], and newer chunks are stored, the read position
    /// moves on to the newest run ([`Swarm::skip_to`]: readers learn what
    /// they skipped), and the wait starts over there; it ends once the
    /// chunk it waits on comes.
    fn settle_first_read(&mut self, now: Time, swarm: &mut Swarm, q: &mut impl PeerTaskQueue) {
        let Some((gap, since)) = self.s.first_gap else {
            return;
        };
        let next = swarm.store().next();
        if next != gap || next.is_none() {
            self.s.first_gap = None;
            return;
        }
        if now - since < FIRST_GAP_WAIT || self.s.have_bin_max < next {
            return;
        }
        let b = self.s.have_bin_max;
        self.s.request_bins.fill_before(b);
        swarm.skip_to(b);
        self.s.first_gap = Some((swarm.store().next(), now));
        for &peer in self.channels.keys() {
            q.enqueue(peer, self.s.key);
        }
    }

    /// Prunes bin times, the request map, the hybrid's maps and request
    /// times behind the window.
    fn gc(&mut self, swarm: &Swarm, now: Time) {
        if self.s.live_window < self.s.have_bin_max {
            self.s
                .bin_times
                .prune(self.s.have_bin_max - self.s.live_window.0);
        }

        let store = swarm.store();
        self.s.request_bins.fill_before(store.store_from());
        let from = store.store_from();
        self.s.held_marks.retain(|&b, _| b >= from);
        if self.s.request_log.is_some() {
            for c in self.channels.values_mut() {
                c.announced.retain(|&b, _| b >= from);
            }
        }
        if self.s.held_log.is_some() {
            for c in self.channels.values_mut() {
                c.expired.retain(|&b, _| b >= from);
            }
        }
        if self
            .s
            .backlog
            .is_some_and(|bl| !bl.pending && store.window_start() >= bl.to)
        {
            self.s.backlog = None;
        }
        self.s.source_bins.reset_before(store.window_start());
        self.s.sent_bins.reset_before(store.window_start());
        self.gc_push(store.window_start());

        // Request times go at the read position or the window start,
        // whichever is later: none before the read position is set (answers
        // still need them to count), and a relay nobody reads from still
        // prunes at its window. A request time left before `next` is a
        // request the peer never answered for a chunk the store got
        // elsewhere: it leaves the flight here, since its deadline finds the
        // chunk and no request time, and settles nothing. Missing chunks
        // behind the window time out at their deadlines.
        let next = store.next();
        if next.is_none() {
            return;
        }
        let mut threshold = next.max(store.window_start());
        // A pending backlog's requests keep their times: its answers count
        // as answers.
        let mut settle = next;
        if let Some(bl) = self.s.backlog.filter(|bl| bl.pending) {
            threshold = threshold.min(bl.from);
            settle = settle.min(bl.from);
        }
        let size = self.s.chunk_size as i64;
        for c in self.channels.values_mut() {
            if let Some(l) = self.s.request_log.as_mut() {
                l.settled(c.peer, settle, &self.s.have_bins, now);
            }
            let settled = c.request_times.take_before(settle);
            if settled > 0 {
                c.controller
                    .on_settled(now, (settled as i64).saturating_mul(size));
            }
            c.request_times.prune(threshold);
        }
    }

    /// The stream restarted (a new epoch): forget it; every channel starts
    /// over with a handshake.
    pub(crate) fn reset(&mut self, now: Time, q: &mut impl PeerTaskQueue) {
        let s = &mut self.s;
        s.bin_times = TimeSet::default();
        s.bin_times_max = Bin::NONE;
        s.peer_have_chunk_rate = Sma::new(15, Duration::SECOND, now);
        s.taken_in = Sma::new(5, Duration::SECOND, now);
        s.have_bins = Map::new();
        s.announce_bins = Map::new();
        s.have_bin_max = Bin(0);
        s.request_bins = Map::new();
        s.source_bins = Map::new();
        s.sent_bins = Map::new();
        s.streams = vec![PeerSchedulerStream::default(); usize::from(s.stream_count)];
        s.subscribers_changed = true;
        s.stream_sources = 0;
        s.first_chunk_set = false;
        s.first_gap = None;
        // The new stream starts at bin 0; see `PeerChannelScheduler::reset`.
        s.peer_max_have_bin = Bin(0);
        s.backlog = None;
        s.unannounced = Map::new();
        s.held_marks.clear();
        if let Some(l) = s.request_log.as_mut() {
            l.close(None, now);
        }

        for c in self.channels.values_mut() {
            c.reset(s, now);
            q.enqueue_now(c.peer, s.key);
        }
        self.reset_push(now);
    }

    /// Chunks were stored: push them to subscribers, queue their HAVEs and
    /// mark them requested. A backlog's chunks are only marked: they are
    /// for local readers. Data-less chunks are held and marked, but
    /// neither pushed nor announced.
    pub(crate) fn consume(
        &mut self,
        bin: Bin,
        now: Time,
        swarm: &Swarm,
        q: &mut impl PeerTaskQueue,
    ) {
        let s = &mut self.s;
        s.set_bin_time(bin, now);
        let store = swarm.store();
        let mixed = store.has_dataless(bin);

        // Hybrid pushes carry the time they were queued, so stale ones can
        // be dropped.
        let queued = if s.push.is_some() { now } else { Time::EPOCH };
        let mut wasted = bin.base_length();
        let mut backlog_new = 0u64;
        // The channels this frame pushes to. Bound: the subscribers.
        let mut pushed: Vec<PeerKey> = Vec::new();
        // With the seed log on, the pushes the peers' full queues refused.
        // Bound: the bin's chunks times the subscribers.
        let mut refused: Vec<(PeerKey, Bin)> = Vec::new();
        {
            let mut it = s.have_bins.iterate_empty_at(bin);
            while let Some(x) = it.next_base() {
                wasted = wasted.saturating_sub(1);
                if let Some(log) = s.held_log.as_mut() {
                    if log.len() < FORECAST_CAP {
                        let m = s.held_marks.remove(&x).unwrap_or_default();
                        log.push(log::Held {
                            bin: x,
                            at: now,
                            expected: m.expected,
                            released: m.released,
                            asked: m.asked,
                            asks: m.asks,
                            last_ask: m.last_ask,
                            ..log::Held::default()
                        });
                    } else {
                        s.held_lost += 1;
                    }
                }
                if s.in_backlog(x) {
                    backlog_new += 1;
                    continue;
                }
                if mixed && store.is_dataless(x) {
                    continue;
                }
                if let Some(stream) = s.streams.get(usize::from(s.bin_stream(x))) {
                    for sub in &stream.subscribers {
                        if sub.start_bin <= x && !pushed.contains(&sub.channel) {
                            pushed.push(sub.channel);
                        }
                        if sub.start_bin > x {
                            continue;
                        }
                        if q.push_data(sub.channel, s.key, x, queued, PeerPriority::High) {
                            if let Some(l) = s.seed_log.as_mut() {
                                l.push_queued(sub.channel, x, queued);
                            }
                        } else {
                            s.tap
                                .emit(s.key, Some(sub.channel), || TapKind::DataRefused {
                                    bin: x,
                                    push: true,
                                });
                            if s.seed_log.is_some() {
                                refused.push((sub.channel, x));
                            }
                        }
                    }
                }
            }
        }
        for (peer, x) in refused {
            if let Some(c) = self.channels.get(&peer) {
                s.seed_refused(c, x, PeerPriority::High, now);
            }
        }
        s.wasted_chunks = s.wasted_chunks.saturating_add(wasted);
        let new = bin.base_length().saturating_sub(wasted);
        let v = swarm.verifier();
        let signed = v
            .signed_at(bin.base_right())
            .map(|last| (v.signed_at(bin.base_left()).unwrap_or(last), last));
        s.push_consumed(bin, new.saturating_sub(backlog_new), signed, now);
        s.source_bins.reset(bin);

        s.have_bins.set(bin);
        // Each stream's newest chunk we hold: its last in the bin.
        let last = bin.base_right();
        let span = 2 * u64::from(s.stream_count.saturating_sub(1));
        let mut x = Bin(last.0.saturating_sub(span).max(bin.base_left().0));
        while x <= last {
            let stream = usize::from(s.bin_stream(x));
            if let Some(st) = s.streams.get_mut(stream) {
                st.head = Some(st.head.map_or(x, |h| h.max(x)));
            }
            x = Bin(x.0 + 2);
        }
        // Keep one window of history behind the store's window: the HAVEs
        // we send never claim more.
        let prune = Bin(store.window_start().0.saturating_sub(s.live_window.0));
        s.have_bins.reset_before(prune);
        let mut hidden = false;
        if let Some(bl) = s.backlog {
            let (l, r) = bin.base();
            let (lo, hi) = (l.max(bl.from), (r + 2).min(bl.to));
            for b in crate::swarm_controller::legacy::bin_range::aligned(lo, hi) {
                s.unannounced.set(b);
            }
            hidden = l >= bl.from && r < bl.to;
            if bl.pending && swarm.store().backlog().is_none() {
                s.backlog = Some(Backlog {
                    pending: false,
                    ..bl
                });
            }
        }
        if !s.unannounced.is_empty() {
            s.unannounced.reset_before(prune);
        }
        let mut covers = [Bin::NONE; 1];
        let mut more = Vec::new();
        if mixed {
            // Each run of chunks with data is announced by its own cover.
            let (mut x, r) = bin.base();
            while x <= r {
                if !store.is_dataless(x) {
                    s.announce_bins.set(x);
                }
                x += 2;
            }
            s.announce_bins.reset_before(prune);
            let (mut x, mut last) = (bin.base_left(), Bin::NONE);
            while x <= r {
                if !store.is_dataless(x) {
                    let hb = s.announce_bins.cover(x);
                    if hb != last {
                        more.push(hb);
                        last = hb;
                    }
                }
                x += 2;
            }
        } else {
            s.announce_bins.set(bin);
            s.announce_bins.reset_before(prune);
            let mut hb = s.announce_bins.cover(bin);
            if hb.is_all() {
                hb = s.announce_bins.root_bin();
            }
            covers[0] = hb;
        }
        let queued = s.uplink_queued();
        for c in self.channels.values_mut() {
            if !hidden {
                for &hb in covers.iter().filter(|b| !b.is_none()).chain(&more) {
                    if c.haves_since.is_nil() {
                        c.haves_since = now;
                    }
                    c.have_bins.set(hb);
                    if !s.unannounced.is_empty() {
                        crate::swarm_controller::legacy::bin_range::subtract_filled(
                            &mut c.have_bins,
                            &s.unannounced,
                            hb,
                        );
                    }
                }
            }
            // Eager modes write the HAVEs (and the pushes) at once, `Off` at
            // the next tick, and so do they the HAVEs that can wait (see
            // the module docs). Every chunk of the frame being handled lands
            // in `have_bins` before the driver polls, so this is one write
            // cycle per frame, not per chunk.
            let waits = match s.mode {
                PushMode::Off => true,
                PushMode::Hybrid => {
                    !pushed.contains(&c.peer) && (queued || now >= c.eager_haves_until)
                }
                _ => false,
            };
            if waits || c.peer_have_bins.filled_at(bin) {
                q.enqueue(c.peer, s.key);
            } else {
                // A hybrid write decides: a push queued to the peer carries
                // them at once, and the hold bounds their wait otherwise.
                if s.mode != PushMode::Hybrid {
                    c.haves_due = true;
                }
                q.enqueue_now(c.peer, s.key);
            }
        }

        let br = bin.base_right();
        if br > s.have_bin_max {
            s.have_bin_max = br;
        }

        s.request_bins.set(bin);
    }

    /// True if we hold base bin `b` or a channel announced it.
    pub(crate) fn held_or_announced(&self, b: Bin) -> bool {
        self.s.have_bins.filled_at(b)
            || self
                .channels
                .values()
                .any(|c| c.peer_have_bins.filled_at(b))
    }

    /// True if every chunk of `[from, to)` we lack is announced by a
    /// channel that can request it: one with a handshake whose request
    /// floor is at or before the chunk. A munro's chunks after one so
    /// announced count too: those past its signed count are announced by
    /// no one, and come with its chunks of data. A rewind waits for no one
    /// else. O(channels × announced runs in the range).
    pub(crate) fn backlog_servable(&mut self, from: Bin, to: Bin, now: Time) -> bool {
        let s = &mut self.s;
        let rate = s.peer_have_chunk_rate.rate(Duration::SECOND, now);
        let mut held = Map::new();
        for c in self.channels.values() {
            if !c.handshake_received {
                continue;
            }
            let lo = c.request_floor(s, rate).max(from);
            crate::swarm_controller::legacy::bin_range::copy_filled(
                &mut held,
                &c.peer_have_bins,
                lo,
                to,
            );
        }
        if s.signature_layer > 0 {
            crate::swarm_controller::legacy::bin_range::fill_to_unit_ends(
                &mut held,
                s.signature_layer,
                from,
                to,
            );
        }
        crate::swarm_controller::legacy::bin_range::empty_covered(&s.have_bins, &held, from, to)
    }

    /// Fetches chunks `[from, to)`, before the store's window, for local
    /// readers: the store's backlog. Extends a backlog it already fetches.
    /// The chunks we lack become requestable, every channel gets a write
    /// cycle, and the backlog's chunks are never announced, pushed or
    /// counted in the store rate.
    pub(crate) fn open_backlog(&mut self, from: Bin, to: Bin, q: &mut impl PeerTaskQueue) {
        let s = &mut self.s;
        // From an earlier backlog's start on, its requests are still
        // marked, or released by their timeouts. The walk starts where the
        // store's backlog does: lower while one is pending, `from` once it
        // ended.
        let (lim, bl) = match s.backlog {
            Some(bl) => (
                bl.from.min(to),
                Backlog {
                    from: if bl.pending { bl.from.min(from) } else { from },
                    to: bl.to.max(to),
                    pending: true,
                },
            ),
            None => (
                to,
                Backlog {
                    from,
                    to,
                    pending: true,
                },
            ),
        };
        if from < lim {
            crate::swarm_controller::legacy::bin_range::reset(&mut s.request_bins, from, lim);
            crate::swarm_controller::legacy::bin_range::copy_filled(
                &mut s.request_bins,
                &s.have_bins,
                from,
                lim,
            );
        }
        s.backlog = Some(bl);
        for &peer in self.channels.keys() {
            q.enqueue_now(peer, s.key);
        }
    }

    /// Ends a pending backlog the store stopped waiting for: complete, or
    /// closed because it stopped fitting. Closes it in the store when a
    /// chunk it lacks can't be requested any more
    /// ([`Self::backlog_servable`]) or its first munro left the verifier's
    /// ring.
    fn check_backlog(&mut self, now: Time, swarm: &mut Swarm) {
        let Some(bl) = self.s.backlog.filter(|bl| bl.pending) else {
            return;
        };
        let open = swarm.store().backlog().is_some()
            && bl.from >= swarm.verifier().verifiable_from()
            && self.backlog_servable(bl.from, bl.to, now);
        if !open {
            swarm.close_backlog();
            self.s.backlog = Some(Backlog {
                pending: false,
                ..bl
            });
        }
    }

    /// Stops fetching the backlog: its chunks stay unrequested.
    pub(crate) fn close_backlog(&mut self, swarm: &mut Swarm) {
        if let Some(bl) = self.s.backlog.filter(|bl| bl.pending) {
            swarm.close_backlog();
            self.s.backlog = Some(Backlog {
                pending: false,
                ..bl
            });
        }
    }

    /// Adds the peer's channel; `id` names the peer in reports.
    pub(crate) fn add_channel(
        &mut self,
        peer: PeerKey,
        id: &[u8],
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) {
        let c = PeerChannelScheduler::new(peer, id, &self.s, now);
        self.channels.insert(peer, c);
        q.enqueue(peer, self.s.key);
    }

    /// Removes the peer's channel: subscriptions both ways end and its
    /// outstanding requests go back to the other channels.
    pub(crate) fn close_channel(
        &mut self,
        peer: PeerKey,
        swarm: &Swarm,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) {
        self.tap_holder_closed(peer, now);
        self.s.route.remove(&peer);
        let Some(c) = self.channels.get_mut(&peer) else {
            return;
        };
        let s = &mut self.s;
        let window_start = swarm.store().window_start();
        let hybrid = s.push.is_some();
        // The pushes still queued to the peer end with its channel.
        if let Some(mut l) = s.seed_log.take() {
            let bits = s.stream_bits;
            let stream = |b: Bin| ((b.0 >> 1) & bits) as Stream;
            l.close(Some(peer), stream, |_, b| s.send_state(c, b), now);
            s.seed_log = Some(l);
        }
        for i in 0..s.stream_count {
            let Some(st) = s.streams.get_mut(usize::from(i)) else {
                continue;
            };
            let removed = st.remove_subscriber(peer);
            if !hybrid && st.source.is_some_and(|src| src.channel == peer) {
                c.close_stream(s, i, window_start);
            }
            s.subscribers_changed |= removed;
            if removed {
                s.seed_decide(now, Some(peer), |s| seed_log::SeedDecisionKind::Closed {
                    stream: i,
                    why: seed_log::SeedClose::Channel,
                    subscribers: s
                        .streams
                        .get(usize::from(i))
                        .map_or(0, |st| st.subscribers.len()),
                });
            }
        }
        c.clear_requests(s);
        // Hybrid: subscriptions to the peer end; what it was expected to
        // push goes to pull.
        self.push_close_channel(peer, q);
        self.channels.shift_remove(&peer);
        q.remove_runner(peer, self.s.key);
    }

    /// Subscribes to `stream` from `peer`, starting at `start_bin`
    /// (`LegacyMut::request_stream`). Outside the hybrid the peer becomes the
    /// stream's source at once, and the stream's bins up to the highest
    /// HAVE, within the tracked HAVE history, are left to it; chunks
    /// requested from other channels stay theirs.
    ///
    /// Refused until the peer's handshake arrived: a STREAM_OPEN before it
    /// is [`StreamOpenOutcome::BeforeHandshake`], so the request would go
    /// unanswered.
    pub(crate) fn do_stream_sub(&mut self, peer: PeerKey, stream: Stream, start_bin: Bin) -> bool {
        if !self.handshake_received(peer)
            || self.s.check_stream(stream).is_err()
            || start_bin >= MAX_BIN
        {
            return false;
        }
        if self.s.push.is_some() {
            // Hybrid: a request like any graft; chunks are expected (with
            // deadlines) only once the peer opens the stream.
            return self.push_subscribe(peer, stream, start_bin);
        }
        let Some(c) = self.channels.get_mut(&peer) else {
            return false;
        };
        let s = &mut self.s;
        s.set_stream_source(stream, peer, start_bin);
        c.add_stream_request(stream, start_bin);

        let so = stream_bin_offset(s.stream_count).0;
        let mut min = start_bin.0 / so * so + stream_bin_offset(stream).0;
        if min < start_bin.0 {
            min += so;
        }
        let lo = s.history_start(s.peer_max_have_bin).0;
        if min < lo {
            min += (lo - min).div_ceil(so) * so;
        }
        let mut b = min;
        while b <= s.peer_max_have_bin.0 {
            s.leave_to_source(Bin(b));
            b += so;
        }
        true
    }

    /// Unsubscribes from `stream` (`LegacyMut::cancel_stream`).
    pub(crate) fn cancel_stream_sub(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        swarm: &Swarm,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) -> bool {
        if !self.channels.contains_key(&peer) || self.s.check_stream(stream).is_err() {
            return false;
        }
        if self.s.push.is_some() {
            return self.push_unsubscribe(peer, stream, now, q);
        }
        let Some(c) = self.channels.get_mut(&peer) else {
            return false;
        };
        c.add_stream_cancel(&mut self.s, stream, swarm.store().window_start());
        true
    }

    fn channel(&mut self, peer: PeerKey) -> Option<(&mut SwarmState, &mut PeerChannelScheduler)> {
        let c = self.channels.get_mut(&peer)?;
        Some((&mut self.s, c))
    }

    /// The swarm's tap buffer.
    pub(crate) fn tap_mut(&mut self) -> &mut Tap {
        &mut self.s.tap
    }

    /// Whether `peer`'s handshake arrived on its channel.
    pub(crate) fn handshake_received(&self, peer: PeerKey) -> bool {
        self.channels
            .get(&peer)
            .is_some_and(|c| c.handshake_received)
    }

    /// The peer's handshake arrived: requests and data may flow.
    pub(crate) fn handle_handshake(&mut self, peer: PeerKey, live_window: u32) {
        if let Some(c) = self.channels.get_mut(&peer) {
            c.peer_live_window = Bin(u64::from(live_window) * 2);
            c.handshake_received = true;
        }
    }

    /// The peer asks for our handshake again: resend it with HAVEs for
    /// everything we have.
    pub(crate) fn handle_restart(&mut self, peer: PeerKey) {
        if let Some((s, c)) = self.channel(peer) {
            c.extra.handshake = true;
            c.have_bins = s.announced();
            // Its channel may be a new one, at the prompt pace.
            c.pace_told = HavePace::Prompt;
        }
    }

    /// The peer asks `pace` of our HAVEs to it.
    pub(crate) fn handle_have_pace(&mut self, peer: PeerKey, pace: HavePace) {
        if let Some(c) = self.channels.get_mut(&peer) {
            c.pace_in = pace;
        }
    }

    /// Data arrived from `peer`: `valid` says whether it verified, `new`
    /// whether it added chunks we didn't have, `signed` when its integrity
    /// unit was signed, if known. Invalid data releases its bin (inside our
    /// window only) to the other channels, which are queued, and this
    /// channel leaves it alone for [`REQUEST_BACKOFF`], so the peer that
    /// sent it can't keep it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn handle_data(
        &mut self,
        peer: PeerKey,
        b: Bin,
        t: Time,
        signed: Option<Time>,
        valid: bool,
        new: bool,
        now: Time,
        window_start: Bin,
        q: &mut impl PeerTaskQueue,
    ) {
        if !self.channels.contains_key(&peer) {
            return;
        }
        if valid && new {
            self.held_from(peer, b);
        }
        if self.s.push.is_some() {
            if valid {
                self.push_data(peer, b, new, signed, now, q);
            } else {
                self.push_invalid(peer, b);
            }
        }
        let Some((s, c)) = self.channel(peer) else {
            return;
        };
        if valid {
            c.quiet_since = Time::NIL;
            c.asked_since = Time::NIL;
            c.unanswered = 0;
        }
        if !valid {
            if crate::peer_bin_ok(b, s.window)
                && b.base_left() >= window_start
                && !s.have_bins.filled_at(b)
            {
                s.request_bins.reset(b);
                s.source_bins.reset(b);
                c.backoff_bins.set(b);
                c.backoff_until = now + REQUEST_BACKOFF;
                for &p in self.channels.keys() {
                    q.enqueue(p, self.s.key);
                }
            }
            return;
        }

        c.enqueue_now = true;
        if !c.handshake_received {
            return;
        }

        let size = (b.base_length() as i64).saturating_mul(s.chunk_size as i64);
        if new {
            s.taken_in.add(size.max(0) as u64, now);
        }
        c.controller.on_delivered(now, size);
        if let Some((_, ts)) = c.request_times.get(b) {
            c.controller.on_answered(now, size, ts, t);
            // A backlog's answers come in bulk: they don't sample how soon
            // a live request is answered.
            if !s.in_backlog(b) {
                c.answer_time.sample(now - ts);
            }
            // Answered: a second copy doesn't ack again, and the timeout
            // doesn't settle it.
            c.request_times.unset(b);
            if let Some(l) = s.request_log.as_mut() {
                l.ended(peer, b, log::RequestEnd::Answered, now);
            }
        }
    }

    /// Data for a chunk already behind our window: useless, but the peer
    /// delivered it, and it answers our request if we made one.
    pub(crate) fn handle_stale_data(&mut self, peer: PeerKey, b: Bin, t: Time, now: Time) {
        let Some((s, c)) = self.channel(peer) else {
            return;
        };
        s.tap
            .emit(s.key, Some(peer), || TapKind::DataStale { bin: b });
        if !c.handshake_received {
            return;
        }
        let size = (b.base_length() as i64).saturating_mul(s.chunk_size as i64);
        c.controller.on_delivered(now, size);
        if let Some((_, ts)) = c.request_times.get(b) {
            c.controller.on_answered(now, size, ts, t);
            c.answer_time.sample(now - ts);
            c.request_times.unset(b);
            if let Some(l) = s.request_log.as_mut() {
                l.ended(peer, b, log::RequestEnd::Answered, now);
            }
        }
    }

    /// The peer announced `b`. Clipped to the tracked history: a HAVE costs
    /// at most [`HISTORY_WINDOWS`] windows of new bins. False if the bin was
    /// refused.
    pub(crate) fn handle_have(&mut self, peer: PeerKey, b: Bin, now: Time) -> bool {
        let Some((s, c)) = self.channel(peer) else {
            return true;
        };
        if !c.handshake_received {
            return true;
        }
        if b >= MAX_BIN {
            return false;
        }

        // A seed's bin times are its publish times: a HAVE can neither set
        // nor prune them.
        if !s.is_seed {
            s.set_bin_time(b, now);
        }

        let br = b.base_right();
        let new_max = c.peer_max_have_bin.max(br);
        let lo = s.history_start(new_max);
        if s.have_log.is_some() || s.request_log.is_some() {
            Self::log_have(s, c, peer, b, lo, now);
        }
        let found;
        {
            let mut it = c.peer_have_bins.iterate_empty_at(b);
            let mut next = it.next_base_after(b.base_left().max(lo));
            found = next.is_some();
            // Only the hybrid needs every new bin: a non-seed's per-stream
            // HAVE lag, and when a seed's neighbour last announced each
            // stream.
            if s.push.is_some() {
                // The sample's place in this HAVE's run of its stream's
                // bins, for the forecast log.
                let mut run = (usize::MAX, 0u32);
                while let Some(x) = next {
                    let stream = usize::from(s.bin_stream(x));
                    // A bin with no time (pruned, or never published by a
                    // seed) gives no sample.
                    let t = s.bin_time(x);
                    if t != Time::EPOCH {
                        if s.is_seed {
                            Self::push_announced(&mut c.push, stream, now);
                        } else {
                            if let Some(log) = s.forecasts.as_mut() {
                                run = if run.0 == stream {
                                    (stream, run.1 + 1)
                                } else {
                                    (stream, 0)
                                };
                                let lag =
                                    c.push.as_ref().and_then(|pc| pc.lag_estimate(stream, now));
                                if log.len() < FORECAST_CAP {
                                    log.push(LagForecast {
                                        at: now,
                                        peer,
                                        stream: stream as u16,
                                        bin: x,
                                        sample: now - t,
                                        estimate: lag,
                                        lazy: c.pace_out == HavePace::Lazy,
                                        first_sight: t == now,
                                        channel_open: c.opened,
                                        run: run.1,
                                    });
                                } else {
                                    s.forecasts_lost += 1;
                                }
                            }
                            Self::push_have_lag(&mut c.push, stream, now - t, now);
                        }
                    }
                    if !s.is_seed
                        && s.streams
                            .get(stream)
                            .is_some_and(|st| st.head.is_none_or(|h| x > h))
                    {
                        Self::push_ahead(&mut c.push, stream, x);
                    }
                    next = it.next_base();
                }
            }
        }
        // Eager modes request what the HAVE offers at once, not at the
        // next tick.
        if found && s.mode != PushMode::Off {
            c.enqueue_now = true;
        }

        c.quiet_since = Time::NIL;
        c.peer_have_bins.set(b);
        c.known_bins.set(b);
        if new_max > c.peer_max_have_bin || b.base_left() < lo {
            c.peer_max_have_bin = new_max;
            c.peer_have_bins.reset_before(lo);
            c.known_bins.reset_before(lo);
        }

        if br > s.peer_max_have_bin {
            if s.peer_max_have_bin != Bin(0) {
                s.peer_have_chunk_rate.add(
                    br.base_offset()
                        .saturating_sub(s.peer_max_have_bin.base_offset()),
                    now,
                );
            }

            if s.push.is_some() {
                // Hybrid: expected by push, with a deadline that releases
                // them to pull.
                let from = s.peer_max_have_bin.max(s.history_start(br));
                s.mark_push_expected(from, br, now);
            } else if s.stream_sources > 0 {
                let mut x = s.peer_max_have_bin.max(s.history_start(br));
                while x <= br {
                    if let Some(src) = s
                        .streams
                        .get(usize::from(s.bin_stream(x)))
                        .and_then(|st| st.source)
                        && x >= src.start_bin
                    {
                        // Left to the source with no deadline, until it
                        // closes the stream or its channel.
                        s.leave_to_source(x);
                    }
                    x += 2;
                }
            }

            s.peer_max_have_bin = br;
        }
        true
    }

    /// The peer requested `b`, arriving at `now`, while the store's window
    /// starts at `window_start`: queue the answer below pushes
    /// ([`SwarmState::answer_priority`]), stamped with `now` (the request's
    /// own timestamp is the peer's clock). False if the bin was refused as
    /// invalid.
    ///
    /// Whatever a peer requests, the channel's queued answers are bins of
    /// the window's span, each adding a chunk the others don't cover, so
    /// they number at most the window's chunks (the most requests a
    /// requester has outstanding, [`max_pending_requests`]), past which
    /// requests are refused as by a full queue. A bin that starts before
    /// the window is never written again, so the answers of those go first
    /// ([`TapKind::DataDropped`], as at write time), and a request for one,
    /// or for a bin past the span, is dropped the same way; a request whose
    /// chunks queued answers cover is answered by them. Once the window is
    /// full its span ends at the newest chunk, so a request for a chunk not
    /// yet stored is dropped: requests sent ahead of what the peer holds (a
    /// requester that doesn't wait for HAVEs) need the span to reach past it.
    pub(crate) fn handle_request(
        &mut self,
        peer: PeerKey,
        b: Bin,
        window_start: Bin,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) -> bool {
        let Some((s, c)) = self.channel(peer) else {
            return true;
        };
        if !c.handshake_received {
            return true;
        }
        c.eager_haves_until = c.eager_haves_until.max(now + EAGER_HAVES_AFTER_REQUEST);
        if !crate::peer_bin_ok(b, s.window) {
            return false;
        }
        // Data-less chunks only: nothing to send.
        if s.have_bins.filled_at(b) && s.announce_bins.empty_at(b) {
            return false;
        }
        let (key, pri) = (s.key, s.answer_priority());
        q.remove_data_before(peer, key, window_start, pri, |x, n, t| {
            for _ in 0..n {
                s.drop_data(peer, x, false);
                s.seed_sent(peer, Some(&*c), x, t, pri, SendFate::Dropped, 0, now);
            }
        });
        let window_end = Bin(window_start.0.saturating_add(s.live_window.0));
        if b.base_left() < window_start || b.base_right() >= window_end {
            s.drop_data(peer, b, false);
            s.seed_sent(peer, Some(&*c), b, now, pri, SendFate::Dropped, 0, now);
            return true;
        }
        if !q.covers_data(peer, key, b, pri) {
            let cap = max_pending_requests(s.window);
            if q.push_answer(peer, key, b, now, pri, cap) {
                s.answers_queued = s.answers_queued.saturating_add(1);
            } else {
                s.answers_refused = s.answers_refused.saturating_add(1);
                s.tap.emit(key, Some(peer), || TapKind::DataRefused {
                    bin: b,
                    push: false,
                });
                if s.seed_log.is_some() {
                    let (mut x, r) = b.base();
                    while x <= r {
                        s.seed_refused(c, x, pri, now);
                        x += 2;
                    }
                }
            }
        }
        c.enqueue_now = true;
        true
    }

    /// The peer cancelled `b`: drop the queued answer, and in hybrid mode
    /// any push of it (at write time, so one queued later is dropped too).
    pub(crate) fn handle_cancel(
        &mut self,
        peer: PeerKey,
        b: Bin,
        window_start: Bin,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) {
        if self.channels.contains_key(&peer) {
            q.remove_data(peer, self.s.key, b, self.s.answer_priority());
            self.push_cancelled(peer, b, window_start, now);
        }
    }

    /// The peer (un)choked us; a choked channel requests nothing.
    pub(crate) fn handle_choke(&mut self, peer: PeerKey, choked: bool) {
        if let Some(c) = self.channels.get_mut(&peer) {
            c.choked = choked;
        }
    }

    /// Queues a pong; only the latest ping's is kept.
    pub(crate) fn handle_ping(&mut self, peer: PeerKey, nonce: u64) {
        if let Some(c) = self.channels.get_mut(&peer) {
            c.extra.pong = Some(nonce);
            c.enqueue_now = true;
        }
    }

    /// A pong counts once, and only for the outstanding ping: its round
    /// trip sets the request timeout, so a forged or repeated pong must not.
    pub(crate) fn handle_pong(&mut self, peer: PeerKey, nonce: u64, now: Time) {
        let Some(c) = self.channels.get_mut(&peer) else {
            return;
        };
        if c.ping_nonce != 0 && nonce == c.ping_nonce {
            c.ping_nonce = 0;
            let rtt = now - Time::from_unix_nanos(nonce as i64);
            c.controller.on_ping_rtt(now, rtt);
        }
    }

    /// A round trip of the link to `peer`, from the driver's path measure,
    /// and the link's delivery rate as of its latest reading: they rank an
    /// adaptive seed's holders and spill their streams. Each sample counts
    /// once: the driver vouches for it.
    pub(crate) fn handle_path_sample(
        &mut self,
        peer: PeerKey,
        rtt: Duration,
        rate: Option<u64>,
        now: Time,
    ) {
        if !self.s.is_seed {
            return;
        }
        if let Some(c) = self.channels.get_mut(&peer) {
            push::seed::round_trip(&mut c.push, rtt, now);
            if let Some(rate) = rate {
                push::seed::delivered(&mut c.push, rate);
            }
        }
    }

    /// The peer asks us to push `stream` from `b`. In hybrid mode the
    /// request first passes admission control and the Thicket constraint; a
    /// declined request is answered with STREAM_CLOSE.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn handle_stream_request(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        b: Bin,
        tail: Bin,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) -> Result<bool, ControlError> {
        let Some((s, c)) = self.channel(peer) else {
            return Ok(true);
        };
        if !c.handshake_received {
            return Ok(true);
        }
        s.check_stream(stream)?;
        if b >= MAX_BIN {
            return Ok(false);
        }
        if self.defer_request(peer, stream, b, tail, now) {
            return Ok(true);
        }
        self.answer_stream_request(peer, stream, b, tail, now, q);
        Ok(true)
    }

    /// Admits or declines `peer`'s STREAM_REQUEST, opening the stream if
    /// admitted.
    fn answer_stream_request(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        b: Bin,
        tail: Bin,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) {
        let (ok, extra) = self.push_admit(peer, stream, now, q);
        if !ok {
            return;
        }
        if let Some((s, c)) = self.channel(peer) {
            let taken = !s
                .streams
                .get(usize::from(stream))
                .is_some_and(|st| st.subscribers.iter().any(|x| x.channel == peer));
            let replaced = c.add_stream_open(s, stream, b, tail, extra, now, q);
            if s.push.is_some() {
                q.enqueue_now(peer, s.key);
            }
            for (x, t) in replaced {
                self.drop_stale_push(peer, x, t, now);
            }
            self.seed_subscribed(peer, stream, taken);
        }
    }

    /// Answers the STREAM_REQUESTs the first wave's ramp held that are due
    /// ([`push::seed::PENDING_MAX`]).
    pub(crate) fn answer_deferred(&mut self, now: Time, q: &mut impl PeerTaskQueue) {
        for x in self.due_requests(now) {
            if self
                .channel(x.peer)
                .is_some_and(|(_, c)| c.handshake_received)
            {
                self.answer_stream_request(x.peer, x.stream, x.b, x.tail, now, q);
            }
        }
    }

    /// The peer unsubscribes from `stream`.
    pub(crate) fn handle_stream_cancel(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        now: Time,
    ) -> Result<(), ControlError> {
        let Some((s, c)) = self.channel(peer) else {
            return Ok(());
        };
        if !c.handshake_received {
            return Ok(());
        }
        s.check_stream(stream)?;
        let removed = s
            .streams
            .get_mut(usize::from(stream))
            .is_some_and(|st| st.remove_subscriber(peer));
        s.subscribers_changed |= removed;
        if removed {
            let kept = self.holder_released(peer, stream);
            self.s
                .seed_decide(now, Some(peer), |s| seed_log::SeedDecisionKind::Released {
                    stream,
                    subscribers: s
                        .streams
                        .get(usize::from(stream))
                        .map_or(0, |st| st.subscribers.len()),
                    kept,
                });
        }
        Ok(())
    }

    /// The peer opened `stream` from `b`. Accepted only while we wait on
    /// the stream from this peer: a source's chunks are left to it, so an
    /// unsolicited open could stall the stream. An open we aren't waiting on
    /// is [`StreamOpenOutcome::Rejected`] if we never asked the peer for
    /// the stream and [`StreamOpenOutcome::Stale`] otherwise. If our request
    /// stands uncancelled then, the peer holds a subscription of ours that
    /// we don't take, and a STREAM_CANCEL goes out at once; it marks the
    /// request cancelled, so each request draws at most one. An open we are
    /// waiting on that starts too far past the request
    /// (`push_open_acceptable`) is stale too: a parent opens no earlier
    /// than its own tail, which may be that far past what we ask for.
    pub(crate) fn handle_stream_open(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        b: Bin,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) -> Result<StreamOpenOutcome, ControlError> {
        let Some((s, c)) = self.channel(peer) else {
            return Ok(StreamOpenOutcome::BeforeHandshake);
        };
        if !c.handshake_received {
            return Ok(StreamOpenOutcome::BeforeHandshake);
        }
        s.check_stream(stream)?;
        let asked = c
            .request_streams
            .get(usize::from(stream))
            .copied()
            .unwrap_or(Bin::NONE);
        if asked.is_none() {
            let sent = c.open_race.get(usize::from(stream)).copied();
            return Ok(match sent.unwrap_or_default() {
                OpenRace::None => StreamOpenOutcome::Rejected,
                OpenRace::Cancelled => StreamOpenOutcome::Stale,
                OpenRace::Requested => {
                    c.push_cancel(stream);
                    q.enqueue_now(peer, s.key);
                    StreamOpenOutcome::Stale
                }
            });
        }
        // A parent with nothing stored yet opens at its tail, `NONE`: from
        // wherever its stream will start, which is where we asked.
        let b = if b.is_none() { asked } else { b };
        if b >= MAX_BIN {
            return Ok(StreamOpenOutcome::Rejected);
        }
        // Hybrid: an open far past what we asked for would never be
        // expected to deliver anything, so it could hold the stream
        // forever; it counts as a decline.
        if !self.push_open_acceptable(peer, stream, b, asked, now, q) {
            return Ok(StreamOpenOutcome::Stale);
        }
        if let Some(r) = self
            .channels
            .get_mut(&peer)
            .and_then(|c| c.request_streams.get_mut(usize::from(stream)))
        {
            // An OPEN may answer an earlier request than the latest, whose
            // own answer is then still to come: the request's bin stays.
            *r = b.max(asked);
        }
        self.s.set_stream_source(stream, peer, b);
        self.push_open(peer, stream, b, now, q);
        Ok(StreamOpenOutcome::Accepted)
    }

    /// The peer stopped (or declined) pushing `stream`.
    pub(crate) fn handle_stream_close(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        window_start: Bin,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) -> Result<(), ControlError> {
        let Some((s, c)) = self.channel(peer) else {
            return Ok(());
        };
        if !c.handshake_received {
            return Ok(());
        }
        s.check_stream(stream)?;
        if s.push.is_some() {
            // A declined request or a shed subscription. Only what this
            // parent was expected to push goes to pull: chunks requested
            // from other channels stay theirs.
            self.push_close(peer, stream, now, q);
        } else {
            // Only the source's chunks go to pull: chunks requested from
            // other channels stay theirs.
            c.close_stream(s, stream, window_start);
        }
        Ok(())
    }

    /// The peer's frame was handled: queue the channel's write cycle, at
    /// once if anything in the frame asked for it.
    pub(crate) fn handle_message_end(
        &mut self,
        peer: PeerKey,
        now: Time,
        q: &mut impl PeerTaskQueue,
    ) {
        let key = self.s.key;
        if let Some(c) = self.channels.get_mut(&peer) {
            if core::mem::take(&mut c.enqueue_now) {
                q.enqueue_now(peer, key);
            } else {
                q.enqueue(peer, key);
            }
            c.controller.on_frame_end(now);
        }
    }

    /// Writes a ping when due, then
    /// [`write0`](PeerChannelScheduler::write0), requests, the report due
    /// to the peer, the HAVEs that go and the pace we ask of the peer if it
    /// changed: `ride` says the frame carries something else to the peer
    /// already, or data after this. A full frame returns
    /// [`codec::Error::NotEnoughSpace`] with what fit left in `cw`.
    pub(crate) fn write(
        &mut self,
        peer: PeerKey,
        now: Time,
        swarm: &Swarm,
        cw: &mut MeteredWriter<'_>,
        ride: bool,
    ) -> Result<(), codec::Error> {
        self.s.flight_others = self
            .channels
            .iter()
            .filter(|&(&k, _)| k != peer)
            .map(|(_, c)| c.controller.in_flight().max(0))
            .sum();
        let Some((s, c)) = self.channel(peer) else {
            return Ok(());
        };
        let room = cw.available();
        // The controller takes a ping a second.
        if now > c.next_ping_time {
            let nonce = now.unix_nanos() as u64;
            cw.write(&Message::Ping(Ping { nonce }))?;
            c.next_ping_time = now + PING_INTERVAL;
            c.ping_nonce = nonce;
        }
        c.write0(swarm, cw)?;
        let wrote = c.write1(s, now, cw);
        self.log_requests(peer, now);
        wrote?;
        let Some((s, c)) = self.channel(peer) else {
            return Ok(());
        };
        c.write_report(cw)?;
        let eager = !s.uplink_queued()
            && haves_go_alone(
                s.is_seed,
                now < c.eager_haves_until,
                c.haves_since,
                now,
                c.hold(),
            );
        // One that goes alone is a frame to ride, for HAVEs too.
        let reads = s.push_read && c.reads_waiting() && s.streams_from(peer) >= MIN_STREAMS;
        let alone = reads && c.reads_due();
        c.write_haves(cw, ride || eager || alone || cw.available() < room)?;
        c.write_pace(cw, ride || alone || cw.available() < room)?;
        if reads {
            c.write_reads(cw, ride || cw.available() < room)?;
        }
        Ok(())
    }

    /// When `peer`'s HAVEs that the last write held go (the channel's
    /// hold); `None` while a queued uplink makes them wait for the tick
    /// anyway.
    pub(crate) fn haves_held(&self, peer: PeerKey, now: Time) -> Option<Time> {
        if self.s.uplink_queued() {
            return None;
        }
        self.channels.get(&peer)?.haves_held(now)
    }

    /// Writes integrity and data for `b`, or for the leftmost part of `b`
    /// that fits, putting the rest back at the front of the queue, and
    /// returns the bin it wrote. `frame_empty` says nothing else is in the
    /// frame: a chunk that doesn't fit then never will, and is dropped.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_data_to(
        &mut self,
        peer: PeerKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
        now: Time,
        out: &mut impl DataOut,
        frame_empty: bool,
        q: &mut impl PeerTaskQueue,
    ) -> Result<Bin, WriteDataError> {
        let push = pri == PeerPriority::High;
        if push && self.push_unwanted(peer, b, t, now) {
            return Err(WriteDataError::Dropped);
        }
        let Some((s, c)) = self.channel(peer) else {
            return Err(WriteDataError::Dropped);
        };
        let mut b = b;
        loop {
            // Data-less chunks are never sent: a bin with some is sent in
            // parts, and its parts without data are dropped.
            if out.has_dataless(b) {
                if b.is_base() || out.is_dataless(b) {
                    s.drop_data(peer, b, push);
                    s.seed_sent(peer, Some(&*c), b, t, pri, SendFate::Dropped, 0, now);
                    return Err(WriteDataError::Dropped);
                }
                q.push_front_data(peer, s.key, b.right(), t, pri);
                b = b.left();
                continue;
            }
            // The chunks are a lower bound on what `b` takes. The integrity
            // depends on what the peer has, so writing it is what tells
            // whether `b` fits; a write that runs out of space is discarded.
            let chunks = (b.base_length() as usize).saturating_mul(s.chunk_size);
            if chunks <= out.room() {
                let known = if push {
                    &c.known_bins
                } else {
                    &c.peer_have_bins
                };
                match out.bin(b, known, now, push) {
                    Ok(n) => {
                        if c.quiet_since.is_nil() {
                            c.quiet_since = now;
                        }
                        c.known_bins.set(b);
                        c.known_bins
                            .reset_before(s.history_start(b.base_right()).min(b.base_left()));
                        s.count_sent(b, pri, t, now);
                        s.tap.emit(s.key, Some(peer), || TapKind::DataSent {
                            bin: b,
                            push,
                            queued: t,
                        });
                        s.seed_sent(peer, Some(&*c), b, t, pri, SendFate::Written, n as u64, now);
                        break;
                    }
                    Err(WriteDataError::NotEnoughSpace) => {}
                    Err(e) => {
                        s.drop_data(peer, b, push);
                        s.seed_sent(peer, Some(&*c), b, t, pri, SendFate::Dropped, 0, now);
                        return Err(e);
                    }
                }
            }
            if b.is_base() {
                if frame_empty {
                    s.drop_data(peer, b, push);
                    s.seed_sent(peer, Some(&*c), b, t, pri, SendFate::Dropped, 0, now);
                    return Err(WriteDataError::Dropped);
                }
                q.push_front_data(peer, s.key, b, t, pri);
                return Err(WriteDataError::NotEnoughSpace);
            }
            q.push_front_data(peer, s.key, b.right(), t, pri);
            b = b.left();
        }
        if push {
            self.note_push(peer, b, t, push::seed::PushFate::Written, now);
        }
        Ok(b)
    }

    /// [`Self::write_data_to`] into `cw`, of `swarm`'s store.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_data(
        &mut self,
        peer: PeerKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
        now: Time,
        swarm: &Swarm,
        cw: &mut MeteredWriter<'_>,
        frame_empty: bool,
        q: &mut impl PeerTaskQueue,
    ) -> Result<Bin, WriteDataError> {
        let mut out = WriterOut { swarm, cw };
        self.write_data_to(peer, b, t, pri, now, &mut out, frame_empty, q)
    }

    /// Diagnostics for one channel.
    pub(crate) fn channel_stats(&self, peer: PeerKey) -> Option<ChannelSchedulerStats> {
        let c = self.channels.get(&peer)?;
        Some(ChannelSchedulerStats {
            handshake_received: c.handshake_received,
            choked: c.choked,
            cwnd: c.controller.in_flight_cap(),
            flight_size: c.controller.in_flight(),
            cto: c.controller.request_timeout(),
            queuing_delay: c.controller.queuing_delay(),
            rtt_mean: c.controller.rtt(),
            min_rtt: c.controller.min_rtt(),
            pending_requests: c.request_bins.len(),
            requests_out: usize::try_from(c.request_times.timed()).unwrap_or(usize::MAX),
            request_time_nodes: c.request_times.size(),
            extra_messages: c.extra.len(),
            peer_max_have_bin: c.peer_max_have_bin,
            peer_have_map_size: map_size(&c.peer_have_bins),
            have_map_size: map_size(&c.have_bins),
            cancel_map_size: map_size(&c.cancel_bins),
            silent: false,
            subscribed: 0,
        })
    }

    /// Diagnostics for the swarm.
    pub(crate) fn stats(&self) -> SwarmSchedulerStats {
        let s = &self.s;
        SwarmSchedulerStats {
            first_chunk_set: s.first_chunk_set,
            have_bin_max: s.have_bin_max,
            peer_max_have_bin: s.peer_max_have_bin,
            wasted_chunks: s.wasted_chunks,
            requests_timed_out: s.requests_timed_out,
            bin_time_nodes: s.bin_times.size(),
            have_map_size: map_size(&s.have_bins),
            request_map_size: map_size(&s.request_bins),
            stream_sources: s.stream_sources,
            subscribers: s.streams.iter().map(|st| st.subscribers.len()).sum(),
            chunks_sent: s.chunks_sent,
            pushed_chunks: s.pushed_chunks,
            distinct_chunks_sent: s.distinct_chunks_sent,
            answers_queued: s.answers_queued,
            answers_refused: s.answers_refused,
            answers_dropped: s.answers_dropped,
            push_wait: s.push_wait,
            answer_wait: s.answer_wait,
        }
    }

    /// The counters of [`Self::stats`] alone, without its map sizes (which
    /// render the maps): cheap enough to read at every edge of fine bins.
    pub(crate) fn counters(&self) -> SwarmCounters {
        let s = &self.s;
        SwarmCounters {
            wasted_chunks: s.wasted_chunks,
            requests_timed_out: s.requests_timed_out,
            chunks_sent: s.chunks_sent,
            pushed_chunks: s.pushed_chunks,
            answers_refused: s.answers_refused,
            answers_dropped: s.answers_dropped,
            push_wait: s.push_wait,
            answer_wait: s.answer_wait,
        }
    }

    /// With the request log on, logs the chunks of `b` the HAVE newly
    /// announces on `c`'s channel, from `lo` (the tracked history), as
    /// `handle_have` takes them ([`log::HaveRecord`]).
    fn log_have(
        s: &mut SwarmState,
        c: &mut PeerChannelScheduler,
        peer: PeerKey,
        b: Bin,
        lo: Bin,
        now: Time,
    ) {
        let mut it = c.peer_have_bins.iterate_empty_at(b);
        let mut next = it.next_base_after(b.base_left().max(lo));
        while let Some(x) = next {
            if s.request_log.is_some() {
                c.announced.entry(x).or_insert(now);
            }
            let stream = s.bin_stream(x);
            if let Some(log) = s.have_log.as_mut() {
                if log.len() < FORECAST_CAP {
                    log.push(log::HaveRecord {
                        at: now,
                        peer,
                        stream,
                        bin: x,
                        channel_open: c.opened,
                    });
                } else {
                    s.haves_lost += 1;
                }
            }
            next = it.next_base();
        }
    }

    /// Records in the request log the requests `peer`'s channel just made
    /// in its request round (`SwarmState::requests_sent`), each with what
    /// was known of its chunk and the rivals the round weighed for it: the
    /// other channels whose route had fresh window room and an
    /// announcement lag for the stream, as `write1`'s `yields` reads them.
    fn log_requests(&mut self, peer: PeerKey, now: Time) {
        let PeerSwarmScheduler { s, channels } = self;
        if s.requests_sent.is_empty() {
            return;
        }
        let sent = std::mem::take(&mut s.requests_sent);
        let Some(c) = channels.get(&peer) else {
            return;
        };
        let at = |o: &PeerChannelScheduler, b: Bin| log::RequestChannel {
            peer: o.peer,
            announced: o.announced.get(&b).copied(),
            predicted: None,
            rtt: o.controller.rtt(),
            channel_open: o.opened,
        };
        let mut records = Vec::with_capacity(sent.len());
        for &(b, timeout) in &sent {
            let stream = s.bin_stream(b);
            let first = match s.bin_time(b) {
                Time::EPOCH => now,
                t => t,
            };
            let rivals = s
                .route
                .iter()
                .filter(|&(&who, r)| who != peer && r.room.is_some_and(|t| now - t <= ROOM_FRESH))
                .filter_map(|(who, r)| {
                    let (mean, horizon) = r.lags.get(usize::from(stream)).copied().flatten()?;
                    let o = channels.get(who)?;
                    Some(log::RequestChannel {
                        predicted: Some((first + mean, first + horizon)),
                        ..at(o, b)
                    })
                })
                .collect();
            records.push(log::RequestRecord {
                at: now,
                stream,
                bin: b,
                timeout,
                released: s.held_marks.get(&b).and_then(|m| m.released),
                asked: at(c, b),
                rivals,
                end: log::RequestEnd::Closed,
                ended: now,
            });
        }
        if let Some(l) = s.request_log.as_mut() {
            for r in records {
                l.sent(r);
            }
        }
        let mut sent = sent;
        sent.clear();
        s.requests_sent = sent;
    }

    /// Turns the forecast log on or off ([`crate::Legacy::set_forecasts`]).
    pub(crate) fn set_forecasts(&mut self, on: bool) {
        if on != self.s.forecasts.is_some() {
            self.s.forecasts = on.then(Vec::new);
        }
        self.set_held_log();
    }

    /// Turns the request log on or off ([`crate::Legacy::set_request_log`]).
    pub(crate) fn set_request_log(&mut self, on: bool) {
        if on != self.s.request_log.is_some() {
            self.s.have_log = on.then(Vec::new);
            self.s.request_log = on.then(log::RequestLog::default);
            for c in self.channels.values_mut() {
                c.announced.clear();
            }
        }
        let seed = on && self.s.is_seed;
        if seed != self.s.seed_log.is_some() {
            self.s.seed_log = seed.then(seed_log::SeedLog::default);
        }
        self.set_held_log();
    }

    /// With the seed log on, the answer gate's pace at `now`
    /// ([`crate::swarm_controller::legacy::answer_gate`]): its rate, its reading, and whether the
    /// rate binds.
    pub(crate) fn seed_answer_rate(
        &mut self,
        rate: u64,
        reading: Option<Duration>,
        engaged: bool,
        now: Time,
    ) {
        if let Some(l) = self.s.seed_log.as_mut() {
            l.answer_rate(rate, reading, engaged, now);
        }
    }

    /// The seed log's records since the last call, and how many its caps
    /// left out ([`crate::Legacy::take_seed_log`]); with `close`, the
    /// pushes still queued end closed first (the scheduler goes).
    pub(crate) fn take_seed_log(&mut self, close: bool, now: Time) -> seed_log::SeedLogTake {
        let s = &mut self.s;
        let Some(mut l) = s.seed_log.take() else {
            return seed_log::SeedLogTake::default();
        };
        if close {
            let channels = &self.channels;
            let bits = s.stream_bits;
            l.close(
                None,
                |b: Bin| ((b.0 >> 1) & bits) as Stream,
                |p, b| {
                    channels
                        .get(&p)
                        .map(|c| s.send_state(c, b))
                        .unwrap_or_default()
                },
                now,
            );
        }
        let out = l.take();
        s.seed_log = Some(l);
        out
    }

    /// The held log is on with the forecast or the request log.
    fn set_held_log(&mut self) {
        let on = self.s.forecasts.is_some() || self.s.request_log.is_some();
        if on != self.s.held_log.is_some() {
            self.s.held_log = on.then(Vec::new);
            self.s.held_marks.clear();
            for c in self.channels.values_mut() {
                c.expired.clear();
            }
        }
    }

    /// Ends the request log's requests open to `peer` as closed, at `now`:
    /// its channel goes ([`Self::close_channel`]).
    pub(crate) fn close_requests(&mut self, peer: PeerKey, now: Time) {
        if let Some(l) = self.s.request_log.as_mut() {
            l.close(Some(peer), now);
        }
    }

    /// The HAVEs' chunks since the last call, and how many the cap left
    /// out ([`crate::Legacy::take_haves`]).
    pub(crate) fn take_haves(&mut self) -> (Vec<log::HaveRecord>, u64) {
        let lost = std::mem::take(&mut self.s.haves_lost);
        (
            self.s
                .have_log
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default(),
            lost,
        )
    }

    /// The requests ended since the last call, and how many the cap left
    /// out ([`crate::Legacy::take_requests`]); with `close`, the open ones
    /// end closed first (the scheduler goes).
    pub(crate) fn take_requests(
        &mut self,
        close: bool,
        now: Time,
    ) -> (Vec<log::RequestRecord>, u64) {
        let Some(l) = self.s.request_log.as_mut() else {
            return (Vec::new(), 0);
        };
        if close {
            l.close(None, now);
        }
        l.take()
    }

    /// The stored chunks the held log's bound left out since the last
    /// call.
    pub(crate) fn take_held_lost(&mut self) -> u64 {
        std::mem::take(&mut self.s.held_lost)
    }

    /// Turns the PUSH_READs on or off ([`crate::Runner::set_push_read`]).
    /// Off, nothing of them is kept.
    pub(crate) fn set_push_read(&mut self, on: bool) {
        self.s.push_read = on;
        if !on {
            self.s.frame = None;
            for c in self.channels.values_mut() {
                c.pushed_to = false;
                if let Some(pc) = c.push.as_mut() {
                    pc.forget_reads();
                }
            }
        }
    }

    /// The chunks handled until the next call come in `frame`: for what
    /// PUSH_READs record, while they are on.
    pub(crate) fn begin_frame(&mut self, frame: FrameMark) {
        self.s.frame = self.s.push_read.then_some(frame);
    }

    /// The number of the unit of the push `b`, as a PUSH_READ of it names it
    /// ([`ReadUnit::unit`](crate::push_read::ReadUnit::unit)).
    #[cfg(test)]
    pub(crate) fn push_unit(&self, b: Bin) -> u32 {
        let read = crate::push_read::ReadUnit {
            bin: self.s.unit_of(b),
            bytes: 0,
            span: Duration::ZERO,
        };
        read.unit()
    }

    /// Turns the parent log on or off ([`crate::Legacy::set_parent_log`]).
    pub(crate) fn set_parent_log(&mut self, on: bool) {
        if on != self.s.parent_log.is_some() {
            self.s.parent_log = on.then(push::ParentLog::default);
        }
    }

    /// The parent log, taken: its changes go to the caller.
    pub(crate) fn take_parent_log(&mut self) -> push::ParentLog {
        self.s
            .parent_log
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// The chunks stored since the last call, and when (the forecast log's
    /// [`crate::Legacy::take_held`]).
    pub(crate) fn take_held(&mut self) -> Vec<log::Held> {
        self.s
            .held_log
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// The forecast log's samples since the last call, and how many the
    /// cap left out.
    pub(crate) fn take_forecasts(&mut self) -> (Vec<LagForecast>, u64) {
        let lost = std::mem::take(&mut self.s.forecasts_lost);
        (
            self.s
                .forecasts
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default(),
            lost,
        )
    }
}

/// Where [`PeerSwarmScheduler::write_data_to`] writes a bin: one channel
/// payload of its integrity messages and DATA, which goes whole or not at
/// all.
pub(crate) trait DataOut {
    /// Some chunk of `b` is data-less.
    fn has_dataless(&self, b: Bin) -> bool;
    /// Every chunk of `b` is data-less.
    fn is_dataless(&self, b: Bin) -> bool;
    /// The payload space left.
    fn room(&mut self) -> usize;
    /// Writes the integrity for a peer that holds `known`, then the data,
    /// of `b`, and returns the bytes of the messages. `NotEnoughSpace`
    /// keeps nothing.
    fn bin(&mut self, b: Bin, known: &Map, now: Time, push: bool) -> Result<usize, WriteDataError>;
}

/// A swarm's store written into one payload.
#[cfg(test)]
struct WriterOut<'s, 'w, 'b> {
    swarm: &'s Swarm,
    cw: &'w mut MeteredWriter<'b>,
}

#[cfg(test)]
impl DataOut for WriterOut<'_, '_, '_> {
    fn has_dataless(&self, b: Bin) -> bool {
        self.swarm.store().has_dataless(b)
    }

    fn is_dataless(&self, b: Bin) -> bool {
        self.swarm.store().is_dataless(b)
    }

    fn room(&mut self) -> usize {
        self.cw.available()
    }

    fn bin(
        &mut self,
        b: Bin,
        known: &Map,
        now: Time,
        _push: bool,
    ) -> Result<usize, WriteDataError> {
        let before = self.cw.available();
        match write_bin(self.swarm, b, known, now, self.cw) {
            Ok(()) => Ok(before.saturating_sub(self.cw.available())),
            Err(WriteDataError::NotEnoughSpace) => {
                self.cw.reset();
                Err(WriteDataError::NotEnoughSpace)
            }
            Err(e) => Err(e),
        }
    }
}

/// Writes the integrity for a peer that has `peer_have`, then the data, for
/// `b`. `NotEnoughSpace` leaves part of it in `cw`.
#[cfg(test)]
fn write_bin(
    swarm: &Swarm,
    b: Bin,
    peer_have: &Map,
    now: Time,
    cw: &mut MeteredWriter<'_>,
) -> Result<(), WriteDataError> {
    match swarm.write_integrity(b, peer_have, cw) {
        Ok(_) => {}
        Err(e) if e.is_not_enough_space() => return Err(WriteDataError::NotEnoughSpace),
        Err(_) => return Err(WriteDataError::Dropped),
    }
    match swarm.write_data(b, now, cw) {
        Ok(_) => Ok(()),
        Err(store::Error::Codec(codec::Error::NotEnoughSpace)) => {
            Err(WriteDataError::NotEnoughSpace)
        }
        Err(_) => Err(WriteDataError::Dropped),
    }
}

/// A proxy for a binmap's memory: the length of its debug dump, which has a
/// line per cell.
fn map_size(m: &Map) -> usize {
    m.debug_string().lines().count()
}

/// Scheduler state of one channel, for diagnostics and tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelSchedulerStats {
    pub handshake_received: bool,
    pub choked: bool,
    /// The request window (in-flight cap) in bytes: LEDBAT's congestion
    /// window.
    pub cwnd: i64,
    /// Bytes requested and not yet answered.
    pub flight_size: i64,
    /// The request timeout (LEDBAT's congestion timeout).
    pub cto: Duration,
    /// LEDBAT's queuing delay ([`Ledbat::queuing_delay`]), `None` before
    /// the channel's first delay sample.
    pub queuing_delay: Option<Duration>,
    /// The smoothed ping round trip.
    pub rtt_mean: Duration,
    /// The smallest recent ping round trip.
    pub min_rtt: Duration,
    /// Request deadlines still to come: requests sent within their request
    /// timeout, answered or not.
    pub pending_requests: usize,
    /// Requests out to the peer: the chunks asked of it that keep a request
    /// time, which its answer, its time out or its settle clears, or the
    /// store's window passing it.
    pub requests_out: usize,
    pub request_time_nodes: usize,
    pub extra_messages: usize,
    pub peer_max_have_bin: Bin,
    /// Lines in the binmaps' debug dumps, roughly their cells.
    pub peer_have_map_size: usize,
    pub have_map_size: usize,
    pub cancel_map_size: usize,
    /// The peer is silent ([`push::SILENT`]): it takes no push from us.
    pub silent: bool,
    /// The streams the peer takes from us as a subscriber.
    pub subscribed: u16,
}

/// Scheduler state of a swarm, for diagnostics and tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwarmSchedulerStats {
    pub first_chunk_set: bool,
    pub have_bin_max: Bin,
    pub peer_max_have_bin: Bin,
    /// Chunks received that we already had.
    pub wasted_chunks: u64,
    /// Requests that timed out unanswered.
    pub requests_timed_out: u64,
    pub bin_time_nodes: usize,
    pub have_map_size: usize,
    pub request_map_size: usize,
    pub stream_sources: usize,
    pub subscribers: usize,
    /// Chunks written to peers: pushes and request answers.
    pub chunks_sent: u64,
    /// Of `chunks_sent`, pushes to subscribers.
    pub pushed_chunks: u64,
    /// Chunks written to anyone at least once (a seed's count of distinct
    /// chunks uploaded).
    pub distinct_chunks_sent: u64,
    /// Requests queued to answer, those a full queue (or the channel's
    /// window of answers) refused, and answers dropped unwritten
    /// ([`TapKind::DataDropped`]): at write time, a part with no data to
    /// write, a chunk no longer stored, or one too big for an empty frame;
    /// before it, at the peer's next request, one whose bin starts before
    /// the store's window, or on arrival, a request for a bin outside the
    /// window's span.
    pub answers_queued: u64,
    pub answers_refused: u64,
    pub answers_dropped: u64,
    /// How long pushes waited from queued to written (hybrid only), and
    /// answers from their request's arrival.
    pub push_wait: WaitHistogram,
    pub answer_wait: WaitHistogram,
}

/// [`SwarmSchedulerStats`]' counters ([`crate::Legacy::swarm_counters`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwarmCounters {
    pub wasted_chunks: u64,
    pub requests_timed_out: u64,
    pub chunks_sent: u64,
    pub pushed_chunks: u64,
    pub answers_refused: u64,
    pub answers_dropped: u64,
    pub push_wait: WaitHistogram,
    pub answer_wait: WaitHistogram,
}

/// Samples the forecast log holds per swarm between the driver's takes.
pub const FORECAST_CAP: usize = 1 << 16;

/// One sample of a neighbour's announcement lag for a stream (the HAVE
/// lag a hybrid viewer keeps per channel), with the estimate it updates
/// as it stood before: how well the estimate forecast when the neighbour
/// would announce the chunk. Times are the node's clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LagForecast {
    /// When the HAVE arrived.
    pub at: Time,
    pub peer: PeerKey,
    pub stream: u16,
    /// The chunk announced.
    pub bin: Bin,
    /// From our first sight of the chunk's unit to the HAVE.
    pub sample: Duration,
    /// The estimate before this sample: its mean, how late a sample still
    /// fits it (its decaying peak or its mean plus two deviations,
    /// whichever is later), its samples so far, and whether it was fresh;
    /// `None` before its first sample.
    pub estimate: Option<LagSnapshot>,
    /// We asked the peer for lazy HAVEs ([`HavePace::Lazy`]).
    pub lazy: bool,
    /// This HAVE set the unit's first-sight time: the sample is zero.
    pub first_sight: bool,
    /// When our channel with the peer opened: a chunk it held before then
    /// comes in the channel's first HAVEs, a backlog rather than an
    /// arrival.
    pub channel_open: Time,
    /// The sample's place in the HAVE's run of bins of its stream: a HAVE
    /// of a whole unit gives one per chunk, the same lag each.
    pub run: u32,
}

/// An announcement-lag estimate as [`LagForecast`] records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LagSnapshot {
    pub mean: Duration,
    pub horizon: Duration,
    pub samples: u32,
    pub fresh: bool,
}

#[cfg(test)]
#[path = "scheduler_peer_test.rs"]
pub(crate) mod tests;
