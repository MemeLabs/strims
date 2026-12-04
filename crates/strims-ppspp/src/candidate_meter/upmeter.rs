// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `upmeter`: the uplink's capacity from what the node's own links carried,
//! from how fast its children saw pushed units arrive, and from a prior of
//! one copy of what the node watches, unless the uplink showed it is full.
//!
//! # Which way it errs
//!
//! The reading decides what a node takes on: a viewer, whether it takes its
//! first child. A reading above the uplink has the node take on more than it
//! can send, and its children stall; one below leaves part of the uplink
//! unused. So every count of the uplink is of bytes something showed gone
//! (an echo of a probe that went behind them, or a reading of what a
//! transport passed on), and a write nothing has shown gone counts for
//! nothing, as it may still wait in its transport: counted, a burst would
//! read as capacity. Each count is a bound from below on the premise its
//! section names, and the reading is the most of them. Children's figures
//! are claims, not counts: they count as far as the section on them says.
//!
//! A driver may read some links' transports and not others, so each link
//! counts by what is known of it: one whose transport is read, by its
//! readings and its echoes; one whose transport isn't, by its echoes alone.
//! Where none is read, what the links carried rests on their echoes alone,
//! and reads lower where those are far apart.
//!
//! # What the links carried
//!
//! A probe goes into a link's byte stream, behind all the node had written
//! to that link ([`MeterInput::LinkWritten`]): wherever the link's bytes
//! queue (the transport, the uplink), they go before the probe. The echo's
//! `in_flight` and `written_since` say how many bytes the link had written
//! before the probe was sent, and the probe had left the node by its echo's
//! arrival, so those bytes had too. Not by the arrival less the path's least
//! round trip (`base`): a peer that held its earlier echoes has a `base`
//! that long, and an echo it then sends at once would place the probe's
//! leaving before it left. Each link's bytes written are kept as of every
//! tick ([`HISTORY`]), and its latest echoes ([`ECHOES`]). Over a span back
//! from the newest echoed probe's send to a tick, each link's bytes written
//! after that tick and before a probe of its own went in after the tick and
//! had gone by that probe's echo: summed over the links, each up to its
//! latest probe echoed by some time, over the time from the tick to then,
//! they are a bound from below on the uplink's rate, however it queues its
//! links' bytes. A peer can only make an echo later, never sooner than its
//! probe arrived, so holding echoes only lowers the bound. The time is a
//! second at least, as the truth is a rate over one: bytes gone within less
//! are what one second carried. Spans of 1 s doubling to 16 s ([`SPANS`])
//! are taken each tick that brings an echo, so a burst counts only once its
//! own link's echoes show it gone. Link bytes become runner bytes by the
//! runner's share of what the node wrote to its links.
//!
//! # What went into the uplink
//!
//! A reading of what a link's transport holds unsent
//! ([`MeterInput::Unsent`]) says the link had passed on, by then, all it
//! had written but that. A ledger keeps, as of each tick, the latest
//! reading's time and how many bytes the transports had passed on as of
//! their latest readings. Where the uplink is one queue, by a probe's echo
//! all that went into it before the probe did, from every link, had left
//! too: the bytes the ledger has between a reading and a later one before
//! the probe went in, over the time from the first to the probe's echo (a
//! second at least), are a bound from below on the uplink's rate as the
//! links' own are, and the higher of the two counts. The probe went in no
//! sooner than its send, nor while a reading had its link's transport
//! still holding bytes written before it, as a transport passes on its
//! link's bytes in order: so the later reading is the latest that did,
//! where it was of every link's transport at once (a reading of another
//! made since may count bytes that went in after the probe, and wait
//! behind it), or else the latest before the send. Each link's count passed
//! on is kept as of every tick for this, with the history below. A probe
//! that waits in its transport goes into the uplink behind what every link
//! passed on meanwhile, so this bound needs no time out for that wait, as
//! the links' own do. It needs no echo from each link, and so goes nearer
//! the newest bytes where links' probes are far apart. A byte counts once a reading after its write shows it passed
//! on, and at that reading's time: a reading comes a tick or so after the
//! writes it covers, and to take the writes since as passed on would count
//! a burst into a transport as gone while it waits there. A link whose
//! transport isn't read adds nothing to the ledger: its bytes count by its
//! echoes alone. Where the uplink holds each link's bytes apart (a fair
//! queue, say), a byte one link passed on may still wait when another
//! link's probe leaves, and the bound reads high by what those queues held
//! over the span.
//!
//! # Full
//!
//! The uplink shows it is full in two ways.
//!
//! **Held back.** Where two links or more have each held back a data frame
//! or more (the largest push or answer frame the node has written: a
//! chunk's) all through 3 s, the node can't get out what it is asked to.
//! What a link holds back is known, where its transport is read, by the
//! reading. Where it isn't, three ways tell, any of which counts: the
//! runner's data queued for the peer
//! ([`ChannelFacts`](super::input::ChannelFacts)) while the runner says all
//! it queues waits on links ([`MeterInput::Queued`]'s `budget` false): the
//! transport took no more; a data frame or more written to the link 3 s ago
//! or more that no echo has shown gone: the probes behind it haven't come
//! back; and the link's probes, as each goes behind the link's bytes: where
//! its least round trip of the last 3 s, less its base, is the time its
//! rate (`rate`) takes to carry a data frame, every probe of those seconds
//! had that much ahead of it. All but the last are of the node's own counts
//! and clock: peers that inflate their bases to hide their probes' waits
//! hide nothing from them, and a peer can hold an echo back but never send
//! it early, so it can only make bytes wait unshown longer. Two links, so
//! one peer that reads slowly, or holds its echoes, moves nothing.
//!
//! **Busy.** A link's least round trip of the last 3 s less its base is a
//! delay every probe of those seconds waited; the least over the links
//! echoed lately, the **standing delay**, is one each link's probes waited,
//! as our uplink's queue makes every link wait alike. Where it is the time
//! to send a data frame at the rate the node sent over those seconds, or
//! more, the queue held that much of our bytes all along. A node that has
//! written no data frame is never busy: a queue of its control alone, a few
//! hundred bytes a second, says more of a peer that held our echoes, or of
//! our downlink that the echoes come back through, than of our uplink.
//! What the uplink carried over a busy span is what the links' own counts
//! above show, the newest of them: its capacity, a bound from below, of the
//! node's own evidence. Each probe echoed in those 3 s waited the standing
//! delay or more, so found that long of our bytes queued, and where each
//! was sent within that delay of the one before, the queue never emptied
//! from the tick before the first of them to the span's end. Over that
//! stretch the uplink carried nothing but what was queued at its start and
//! what went in during it (what the transports took less what they hold as
//! last read: more where a link isn't read, which only loosens the bound),
//! and what was queued at its start had gone before any probe sent since
//! came back: the least of that over those probes makes the time, and the
//! rate over the stretch less it is a bound from above.
//!
//! **What full does.** The prior below is no longer taken, and a child's
//! figure counts no higher than the node's own evidence. A busy span's
//! capacity adds to the held evidence; where its bound from above is below
//! the held evidence, that evidence is of an uplink that has since stepped
//! down (other traffic took part of it, say), and the capacity replaces it.
//! Below the bound, earlier evidence stands: a busy span's capacity reads
//! short of the uplink by the time its bytes waited in the queue, so it is
//! no better a count than what the uplink showed when its queue was short.
//! Busy spans whose stretches overlap make a busy period, over which the
//! queue never emptied either (a probe that found the standing delay's
//! worth queued leaves it queued that long after its send), and the
//! period's bound from above, by the same reckoning from its start, nears
//! the uplink the longer it runs, as what was queued at its start counts
//! for less of it: an uplink that steps down to a long queue sheds what it
//! showed before as the period goes on, for as long as the ledger reaches
//! back ([`LEDGER`]). Over a span that starts before a busy span's end, a
//! bound counts only where the bound from above allows it, for the same
//! reason. The evidence of a full uplink is that of the links that showed
//! it: it stands while two of the links that held back (or one that waited
//! out a busy span) are still here, and no longer than the evidence
//! lifetime ([`HOLD`]).
//!
//! # Children's figures
//!
//! A child reports the span over which it read a pushed unit's frames
//! ([`PushReadReport`](crate::PushReadReport)). Frames we wrote back to back
//! leave the uplink one after another, so the span past the first frame is
//! the time the uplink took to carry the rest: `(bytes - first frame) /
//! span` is the rate it ran at for that child. Only a data channel's child
//! is taken, as there a read is one frame (a stream's read takes whatever
//! has arrived, so its span says little of the uplink), and only where we
//! wrote the unit's frames within the span the child read them over: frames
//! arrive spread no less than they left, so a span shorter than our writes
//! says the path bunched them, and isn't the uplink's. Other children's
//! frames between a unit's own only make its rate lower, so a child's best
//! unit is its figure, kept for the evidence lifetime. The children's
//! figure is the lower median of those of the children here, and needs two:
//! one child's claim never moves it, and a minority can move it no further
//! than an honest child's figure. A child's figure is never held past its
//! child: when the child goes, so does its figure.
//!
//! A child's figure is its claim, and the node's own evidence gives a bound
//! on the uplink from above only once the uplink is full. So where most of
//! the children lie, their figure lifts the reading until the node, taking
//! on what the reading allows, fills its uplink and shows it full; from
//! then on a child's figure counts no higher than the node's own evidence.
//! The uplink shows full 3 s after two of its links hold a data frame back
//! (or at the first busy span, which peers that inflate their bases can
//! hide). Where the transports are read, that is as soon as they hold one;
//! where they aren't, as soon as the runner's queues do, or, where the
//! transports take all, once a frame has waited 3 s unshown by echoes: a
//! lie that lifts the reading k-fold overfills the uplink up to k-fold, so
//! its queue's wait grows by k - 1 seconds a second and passes 3 s within
//! 3 / (k - 1) s of the node filling; a frame written then waits its 3 s
//! unshown, and 3 s on the uplink shows full: 3 / (k - 1) + 6 s in all.
//! The cap stands as the evidence of a
//! full uplink does (above), so while the same peers stay, the lie can lift
//! the reading again at most once every five to ten minutes, and then again
//! only until the uplink fills.
//!
//! # Prior
//!
//! A swarm can only serve its viewers if they upload, on average, the copy
//! each of them takes: until the uplink shows it is full, the node is taken
//! to carry one whole copy of each swarm it is in, or more where measured.
//!
//! # Neighbours lie
//!
//! - A probe's echo can come no sooner than the probe arrived, and the
//!   links' counts end at echoes' arrivals: a peer that holds its echoes, or
//!   held earlier ones, only lowers them.
//! - The standing delay is least over links, so a peer that holds its
//!   echoes makes a busy span only where it is the node's one link, and
//!   then only to read what the node's own counts show; a peer that
//!   inflates its base to hide its probes' waits hides no transport's
//!   holding and no queue of the runner's. The bound from above takes its
//!   time from probes' round trips, which a peer that holds its echoes
//!   only makes longer, and the bound looser.
//! - Holding back needs two links. Two peers that read slowly, or hold
//!   their echoes, can show the uplink full, which only ends the prior and
//!   caps the children's figure: the reading falls to the node's own
//!   evidence while they stay.
//! - Children: above.
//! - Nothing a peer caused outlasts the peer: its figure and its links'
//!   part in showing the uplink full go when it goes.
//!
//! # Holding
//!
//! A node's uplink doesn't shrink because it stops pushing: the reading
//! holds the most the evidence showed, for the evidence lifetime
//! ([`HOLD`]), unless a busy span's bound from above shows the uplink full
//! with less.
//!
//! # Memory
//!
//! About 800 KiB a node, whatever its peer count: most of it each tracked
//! peer's [`HISTORY`] of bytes written and passed on, 2 KiB a peer, for
//! [`MAX_PEERS`] (the derivation is at [`SPANS`]). All of it is built at
//! construction, on the heap.

use strims_base::time::{Duration, Time};

use super::CandidateMeter;
use super::input::{Class, Delivered, MeterInput, MeterLinkKind, MeterTick};
use crate::{PeerKey, SwarmKey};

/// Peers tracked one by one: the most peer connections a browser node holds
/// at once (strims-wasm's cap, as browsers cap a page's connections and each
/// holds ICE, DTLS and SCTP state), so a browser node tracks every peer. A
/// native node has no such cap; a peer past these counts in no link's bound,
/// no figure and no holding back, so for it the reading only reads lower.
const MAX_PEERS: usize = 256;
/// Pushed units remembered per peer. A child reports the newest two units
/// closed since its last report, at most one report a tick, and a unit
/// closes within a tick of its last frame, so the units it reports are
/// among the last few we pushed it.
const UNITS: usize = 8;
/// Reports taken from one tick: a child sends at most one a tick, and only
/// tracked peers' count, so twice [`MAX_PEERS`] leaves room for as many
/// again from children that break that rule; past it, a tick's reports go
/// unread, which only bounds the tick's work.
const MAX_REPORTS: usize = 2 * MAX_PEERS;
/// Swarms summed for the prior: a bound on a tick's work alone, with the
/// channels gone over ([`MAX_CHANNELS`]) a bound on a tick's search of them.
/// A person watches a few streams at once, and a node is in a swarm only
/// for a stream it watches or serves; past this many swarms the prior
/// counts no more of them, so it is only lower.
const MAX_SWARMS: usize = 64;
/// Channels gone over a tick for what the runner queues: every tracked
/// peer in every counted swarm.
const MAX_CHANNELS: usize = MAX_PEERS * MAX_SWARMS;
/// How long evidence stands: the driver's path measure takes a path's least
/// round trip over ten minutes as its base, so it holds a path to stand
/// that long. The uplink's capacity is a fact of the same path: evidence of
/// it stands as long and no longer. Kept in two halves ([`Aging`]), a piece
/// of evidence stands five to ten minutes after it was seen.
const HOLD: Duration = Duration::from_secs(600);
/// How fresh a link's latest echo is to make a busy span's end: probes go
/// out a second apart at least once anything was written, so a busy link
/// has one this fresh.
const SECOND: Duration = Duration::SECOND;
/// The span of a link's least round trip
/// ([`PathReading::recent_min`](strims_base::path::PathReading)), over
/// which the standing delay says the queue never emptied, and over which
/// links hold back to show the uplink full.
const STANDING: Duration = Duration::from_secs(3);
/// The span a swarm's `stream_rate` is of: its last two seconds' chunks.
/// Once its chunks span longer, its `early_rate` is of more of them.
const STREAM_RATE_SPAN: Duration = Duration::from_secs(2);
/// Ticks in the ledgers: 102.4 s of 100 ms ticks. A probe's send is its
/// echo's arrival less its round trip, which on a congested link runs to
/// tens of seconds; the ledgers reach back past that and the longest span.
const LEDGER: usize = 1024;
/// The spans a bound is taken over, back from the newest echoed probe's
/// send: doubling from the second the truth is a rate over. A longer span's
/// bound is less shortened by the time bytes wait before they go, a shorter
/// one's less by idle time, and each costs a tracked peer a tick's counts
/// of history, written and passed on, 8 bytes, over its length and half
/// again ([`HISTORY`]). The meter is held
/// under a MiB, a few percent of the media a tab running video buffers:
/// the rest of the meter takes about 100 KiB, so a tracked peer
/// ([`MAX_PEERS`]) gets about 3.6 KiB, its units, echoes and counts take
/// under 1 KiB of it, and the rest holds some 340 ticks: the longest span
/// whose length and half again fit is 16 s.
const SPANS: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
];
/// Ticks of each link's written bytes kept: the longest span ([`SPANS`]) and
/// half again, as a span reaches back from the newest echoed probe's send,
/// which is behind the latest tick by that probe's round trip: 256 ticks of
/// 100 ms, so a span reaches back whole from a probe whose round trip is up
/// to 9.6 s. Past that, a span's start is a later tick's count, and its
/// bound only lower.
const HISTORY: usize = 256;
/// Probes' sends and round trips kept, for a busy span's bound from above:
/// its 3 s of probes, 200 ms or more apart, on 16 busy links. With more,
/// the probes kept are the newest, and the bound only looser.
const WAITS: usize = 256;
/// Echoes kept per link, so a link whose latest probe came back after
/// another link's still adds what an earlier one of its own shows gone by
/// then. A link's probes go out 200 ms apart or more, a second or so apart
/// where little is written: eight reach 1.6 s back at least, past a
/// second's probing and the most links' waits differ by on a node that
/// isn't held back. Where links' latest echoes are further apart, a link
/// adds no older echo's bytes, and the bound is only lower.
const ECHOES: usize = 8;
/// The least span taken: the child's stamps step by up to a millisecond,
/// so a shorter span is its clock's step, not the time the frames took.
const MIN_SPAN: Duration = Duration::MILLISECOND;

/// The most of some evidence seen over [`HOLD`], in two halves: what was
/// seen in the current half, and in the one before. A half moves on once it
/// is half of [`HOLD`] old, so evidence stands five to ten minutes.
#[derive(Clone, Copy)]
struct Aging {
    since: Time,
    now: f64,
    before: f64,
}

impl Aging {
    const NONE: Aging = Aging {
        since: Time::NIL,
        now: 0.0,
        before: 0.0,
    };

    /// Drops what is older than its lifetime, as of `at`.
    fn age(&mut self, at: Time) {
        if at - self.since >= HOLD / 2 {
            self.before = if at - self.since < HOLD {
                self.now
            } else {
                0.0
            };
            self.now = 0.0;
            self.since = at;
        }
    }

    fn add(&mut self, at: Time, v: f64) {
        self.age(at);
        self.now = self.now.max(v);
    }

    /// Replaces all it held with `v`, seen at `at`.
    fn set(&mut self, at: Time, v: f64) {
        *self = Aging {
            since: at,
            now: v,
            before: 0.0,
        };
    }

    fn get(&self) -> f64 {
        self.now.max(self.before)
    }
}

#[derive(Clone, Copy)]
struct UnitRec {
    swarm: SwarmKey,
    unit: u32,
    frames: u32,
    bytes: u64,
    first_frame: u64,
    first: Time,
    last: Time,
}

#[derive(Clone, Copy)]
struct Peer {
    key: Option<PeerKey>,
    data_channel: bool,
    unsent: u64,
    units: [Option<UnitRec>; UNITS],
    next_unit: usize,
    /// Its best figure as a child.
    figure: Aging,
    /// Its link's latest echo taken.
    last_echo: Time,
    /// Link bytes written to it, all told.
    written: u64,
    /// Link bytes its transport had passed on as of its latest reading.
    passed: u64,
    /// Its transport's holding has been read: then the reading, not its
    /// probes, says whether it holds data back.
    read: bool,
    /// Its probes of the last 3 s each had a data frame or more ahead, or
    /// the runner holds that much for it that its link wouldn't take.
    queued: bool,
    /// When its link last held data back with another all through 3 s.
    backed_at: Time,
    /// When its link last waited out a busy span.
    busy_at: Time,
    /// The latest send of its link's probes echoed.
    newest: Time,
    /// Its link's bytes written before the probes echoed: all gone.
    shown: u64,
    /// Its link's latest echoes, oldest first from `next_echo`.
    echoes: [Option<Echo>; ECHOES],
    next_echo: usize,
    /// `written` as of each tick, by the tick's number, its low 32 bits
    /// ([`count_at`]).
    history: [u32; HISTORY],
    /// `passed` as of each tick, likewise.
    passed_history: [u32; HISTORY],
    /// The ticks whose latest reading of its transport was the latest of
    /// any, a bit each.
    read_with_all: [u64; HISTORY / 64],
    /// When its transport was last read.
    read_at: Time,
}

/// A probe echoed: when it was sent, how many link bytes had been written
/// to the link before it, and by when it had left.
#[derive(Clone, Copy)]
struct Echo {
    sent: Time,
    before: u64,
    /// By when it had left the node: its echo's arrival.
    left: Time,
}

impl Peer {
    const EMPTY: Peer = Peer {
        key: None,
        data_channel: false,
        unsent: 0,
        units: [None; UNITS],
        next_unit: 0,
        figure: Aging::NONE,
        last_echo: Time::NIL,
        written: 0,
        passed: 0,
        read: false,
        queued: false,
        backed_at: Time::NIL,
        busy_at: Time::NIL,
        newest: Time::NIL,
        shown: 0,
        echoes: [None; ECHOES],
        next_echo: 0,
        history: [0; HISTORY],
        passed_history: [0; HISTORY],
        read_with_all: [0; HISTORY / 64],
        read_at: Time::NIL,
    };
}

/// A count as it was when its low 32 bits were `kept`, from the count
/// `now`: now less how far it has moved since, which the low bits give
/// exactly while that is under 4 GiB. A link moves far less in the
/// history's 25.6 s; a count kept longer ago, over a gap in the ticks,
/// comes out no lower than it was, so the bytes after it fewer.
fn count_at(now: u64, kept: u32) -> u64 {
    now.saturating_sub(u64::from((now as u32).wrapping_sub(kept)))
}

/// What made a reading, for study.
#[derive(Clone, Copy, Debug)]
pub struct Parts {
    pub held: f64,
    pub prior: f64,
    pub busy: Option<f64>,
    pub ceiling: bool,
    pub dispersion: Option<f64>,
    pub sent_peak: f64,
}

/// The meter (see the [module docs](self)).
pub struct Meter {
    peers: Box<[Peer; MAX_PEERS]>,
    /// Link bytes taken since the last tick.
    link_tick: u64,
    /// Runner bytes taken since the last tick.
    taken_tick: u64,
    link_total: u64,
    taken_total: u64,
    unsent_sum: u64,
    /// What removed peers' transports held unsent: it never left.
    dropped: u64,
    /// What had gone into the uplink by the first tick.
    sent_base: Option<u64>,
    /// Link bytes that went into the uplink since the first tick, for a
    /// busy span's test and its bound from above: what the transports took
    /// less what they hold unsent as last read, all they took where a link
    /// isn't read.
    sent_total: u64,
    /// Each tick's time and `sent_total` as of it, oldest first from
    /// `ledger_next - ledger_len`.
    ledger: Box<[(Time, u64); LEDGER]>,
    /// Link bytes the transports had passed on, as read, all told.
    passed_total: u64,
    /// When the latest reading came.
    read_at: Time,
    /// As of each tick, the latest reading's time and `passed_total`.
    read_ledger: Box<[(Time, u64); LEDGER]>,
    ledger_next: usize,
    ledger_len: usize,
    ticks_seen: u64,
    /// Room to sort the links' echoes by their arrival.
    gone: Box<[(Time, usize, u64); MAX_PEERS * ECHOES]>,
    /// Room for the tracked peers' keys, sorted, with their slots.
    keys: Box<[(PeerKey, usize); MAX_PEERS]>,
    figures: [f64; MAX_PEERS],
    /// The most the node's own evidence showed, in runner bytes a second.
    held: Aging,
    /// The newest bound the links' counts gave, in runner bytes a second.
    fresh: Option<f64>,
    /// The uplink has shown it is full, by evidence that still stands.
    full: bool,
    /// The latest busy span's end, while its evidence stands: bounds of
    /// spans that start before it count no higher than `upper`.
    full_from: Time,
    /// The latest busy span's bound from above, in runner bytes a second.
    upper: f64,
    /// The busy period's start, while one runs: busy spans whose stretches
    /// never idle overlap.
    period_from: Time,
    /// Up to when it never idled, as far as known.
    period_to: Time,
    /// How long after its start what was queued then had gone.
    period_drained: Duration,
    /// Probes echoed: when each was sent and its round trip.
    waits: [(Time, Duration); WAITS],
    next_wait: usize,
    /// Since when two links or more have held data back, if they do.
    held_back_since: Time,
    /// All the runner queues waits on links ([`MeterInput::Queued`]'s
    /// `budget` false).
    queue_on_links: bool,
    /// Busy at the last tick, and what it carried.
    busy: Option<f64>,
    dispersion_now: Option<f64>,
    /// The largest data frame the runner wrote: a chunk's frame.
    data_frame: Aging,
    /// One copy of each swarm the node is in, as of the last tick.
    prior: f64,
    ticked: bool,
}

impl Default for Meter {
    fn default() -> Self {
        Self::new()
    }
}

/// `N` of `v`, built on the heap: a browser's stack is small, and an array
/// built on it first would take hundreds of KiB.
fn boxed<T: Copy, const N: usize>(v: T) -> Box<[T; N]> {
    vec![v; N]
        .into_boxed_slice()
        .try_into()
        .unwrap_or_else(|_| Box::new([v; N]))
}

impl Meter {
    pub fn new() -> Meter {
        Meter {
            peers: boxed(Peer::EMPTY),
            link_tick: 0,
            taken_tick: 0,
            link_total: 0,
            taken_total: 0,
            unsent_sum: 0,
            dropped: 0,
            sent_base: None,
            sent_total: 0,
            ledger: boxed((Time::NIL, 0)),
            passed_total: 0,
            read_at: Time::NIL,
            read_ledger: boxed((Time::NIL, 0)),
            ledger_next: 0,
            ledger_len: 0,
            ticks_seen: 0,
            gone: boxed((Time::NIL, 0, 0)),
            keys: boxed((PeerKey::default(), 0)),
            figures: [0.0; MAX_PEERS],
            held: Aging::NONE,
            fresh: None,
            full: false,
            full_from: Time::NIL,
            upper: f64::INFINITY,
            period_from: Time::NIL,
            period_to: Time::NIL,
            period_drained: Duration::ZERO,
            waits: [(Time::NIL, Duration::ZERO); WAITS],
            next_wait: 0,
            held_back_since: Time::NIL,
            queue_on_links: false,
            busy: None,
            dispersion_now: None,
            data_frame: Aging::NONE,
            prior: 0.0,
            ticked: false,
        }
    }

    fn find(&mut self, key: PeerKey) -> Option<&mut Peer> {
        self.peers.iter_mut().find(|p| p.key == Some(key))
    }

    /// A slot for a peer that came, if one is free.
    fn add(&mut self, key: PeerKey) {
        if self.find(key).is_some() {
            return;
        }
        if let Some(p) = self.peers.iter_mut().find(|p| p.key.is_none()) {
            *p = Peer {
                key: Some(key),
                ..Peer::EMPTY
            };
        }
    }

    fn remove(&mut self, key: PeerKey) {
        if let Some(p) = self.find(key) {
            // What it held unsent never left the node.
            let u = p.unsent;
            *p = Peer::EMPTY;
            self.unsent_sum = self.unsent_sum.saturating_sub(u);
            self.dropped += u;
        }
    }

    fn pushed(&mut self, at: Time, peer: PeerKey, swarm: SwarmKey, unit: u32, bytes: u64) {
        let Some(p) = self.find(peer) else { return };
        for r in p.units.iter_mut().flatten() {
            if r.swarm == swarm && r.unit == unit {
                r.frames += 1;
                r.bytes += bytes;
                r.last = at;
                return;
            }
        }
        put(
            &mut p.units,
            &mut p.next_unit,
            Some(UnitRec {
                swarm,
                unit,
                frames: 1,
                bytes,
                first_frame: bytes,
                first: at,
                last: at,
            }),
        );
    }

    fn unsent(&mut self, at: Time, peer: PeerKey, bytes: Option<u64>) {
        let Some(p) = self.find(peer) else { return };
        let old = p.unsent;
        let new = bytes.unwrap_or(0);
        p.unsent = new;
        // What the link had passed on by now, as read: only rising.
        let mut more = 0;
        if let Some(b) = bytes {
            p.read = true;
            p.read_at = at;
            let passed = p.written.saturating_sub(b);
            more = passed.saturating_sub(p.passed);
            p.passed = p.passed.max(passed);
        }
        self.unsent_sum = (self.unsent_sum + new).saturating_sub(old);
        self.passed_total += more;
        if bytes.is_some() {
            self.read_at = at;
        }
    }

    /// Runner bytes a link byte stands for: the runner's share of what the
    /// node wrote to its links. The rest is the links' framing, the link
    /// measure's probes and whatever else shares a link; it took its share
    /// of the uplink as of the links, and where the uplink fills, the
    /// runner's frames grow and the rest doesn't, so the share then is no
    /// less: a bound from below. A frame the runner wrote counts before its
    /// transport takes it, so the share runs over one only for that while:
    /// at most one.
    fn runner_ratio(&self) -> f64 {
        if self.link_total == 0 || self.taken_total == 0 {
            return 1.0;
        }
        (self.taken_total as f64 / self.link_total as f64).min(1.0)
    }

    fn reports(&mut self, at: Time, tick: &MeterTick) {
        for rep in tick.reports.iter().take(MAX_REPORTS) {
            let Some(p) = self.find(rep.peer) else {
                continue;
            };
            if !p.data_channel {
                continue;
            }
            for ru in rep.units.iter().flatten() {
                let Some(rec) = p
                    .units
                    .iter()
                    .flatten()
                    .find(|r| r.swarm == rep.swarm && r.unit == ru.unit())
                    .copied()
                else {
                    continue;
                };
                // A unit of one frame has no bytes past its first: its rate
                // is none, and counts for nothing.
                if u64::from(ru.bytes) != rec.bytes || ru.span < MIN_SPAN {
                    continue;
                }
                if rec.last - rec.first > ru.span {
                    continue;
                }
                let rate = (rec.bytes - rec.first_frame) as f64 / ru.span.as_secs_f64();
                p.figure.add(at, rate);
            }
        }
    }

    /// The lower median of the figures of the children here, of two
    /// children or more; while the uplink is full, each no higher than the
    /// node's own evidence.
    fn dispersion(&mut self, at: Time) -> Option<f64> {
        let cap = if self.full {
            self.held.get()
        } else {
            f64::INFINITY
        };
        let mut n = 0;
        for p in self.peers.iter_mut().filter(|p| p.key.is_some()) {
            p.figure.age(at);
            let f = p.figure.get();
            if f > 0.0
                && let Some(slot) = self.figures.get_mut(n)
            {
                *slot = f.min(cap);
                n += 1;
            }
        }
        if n < 2 {
            return None;
        }
        let f = self.figures.get_mut(..n)?;
        f.sort_unstable_by(f64::total_cmp);
        f.get((n - 1) / 2).copied()
    }

    /// The ledger's latest entry at or before `t`.
    fn ledger_at(&self, t: Time) -> Option<(Time, u64)> {
        self.entry_at(&self.ledger, t)
    }

    /// What the transports had passed on into the uplink ahead of a probe on
    /// the link in `slot`, with `before` bytes written to that link before
    /// it: as of the latest tick whose reading had the link still holding
    /// some of those, where it was read with every other. The probe passed
    /// on after them, so after all the others had passed on by then.
    fn passed_ahead(&self, slot: usize, before: u64) -> Option<u64> {
        let p = self.peers.get(slot).filter(|p| p.read)?;
        let last = self.ticks_seen.checked_sub(1)?;
        let first = self.ticks_seen - (HISTORY.min(self.ledger_len) as u64);
        // Its count passed on only rises: the ticks it held some are the
        // earlier ones.
        let holding = |t: u64| {
            p.passed_history
                .get(t as usize % HISTORY)
                .is_some_and(|&c| count_at(p.passed, c) < before)
        };
        let (mut lo, mut hi) = (first, last + 1);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if holding(mid) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let with_all = |t: u64| {
            let n = t as usize % HISTORY;
            p.read_with_all
                .get(n / 64)
                .is_some_and(|w| w & (1u64 << (n % 64)) != 0)
        };
        let t = (first..lo).rev().find(|&t| with_all(t))?;
        let back = (self.ticks_seen - t) as usize;
        let (at, total) = self
            .read_ledger
            .get((self.ledger_next + LEDGER - back) % LEDGER)
            .copied()?;
        (!at.is_nil()).then_some(total)
    }

    /// The latest reading at or before `t` and what the transports had
    /// passed on as of it.
    fn passed_at(&self, t: Time) -> Option<(Time, u64)> {
        self.entry_at(&self.read_ledger, t)
            .filter(|e| !e.0.is_nil())
    }

    /// A ledger's latest entry at or before `t`, of those kept.
    fn entry_at(&self, ledger: &[(Time, u64); LEDGER], t: Time) -> Option<(Time, u64)> {
        let len = self.ledger_len;
        let first = self.ledger_next + LEDGER - len;
        let get = |k: usize| ledger.get((first + k) % LEDGER).copied();
        let (mut lo, mut hi) = (0, len);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if get(mid)?.0 <= t {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        get(lo.checked_sub(1)?)
    }

    /// The latest tick at or before `t`, or the earliest kept if none is,
    /// with its number.
    fn tick_at(&self, t: Time) -> Option<(Time, u64)> {
        let len = self.ledger_len;
        let first = self.ledger_next + LEDGER - len;
        let get = |k: usize| self.ledger.get((first + k) % LEDGER).map(|e| e.0);
        let (mut lo, mut hi) = (0, len);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if get(mid)? <= t {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let k = lo.saturating_sub(1);
        Some((get(k)?, self.ticks_seen - (len - k) as u64))
    }

    /// A span's bound, unless the latest busy span's bound from above says
    /// otherwise: a span that starts before that busy span's end and reads
    /// above it is of an uplink that has since stepped down.
    fn counted(&self, from: Time, rate: f64) -> Option<f64> {
        (from >= self.full_from || rate <= self.upper).then_some(rate)
    }

    /// The most the ledger shows gone, in link bytes a second, by a probe
    /// sent at `sent` whose echo came at `left`, with `total` passed on into
    /// the uplink ahead of it, over the spans back from its send: each a
    /// second or more, as its reading is at least a span before the send.
    fn confirmed(&self, total: u64, sent: Time, left: Time) -> Option<f64> {
        let mut best: Option<f64> = None;
        for span in SPANS {
            let Some((from, before)) = self.passed_at(sent - span) else {
                continue;
            };
            let rate = total.saturating_sub(before) as f64 / (left - from).as_secs_f64();
            if let Some(rate) = self.counted(from, rate) {
                best = Some(best.map_or(rate, |b| b.max(rate)));
            }
        }
        best
    }

    /// The most the links carried together, in link bytes a second, over
    /// the spans back from the newest echoed probe's send: each link's
    /// bytes written after the tick that starts the span and before its
    /// latest echoed probe had gone by that probe's echo, so the bytes of
    /// the links whose probes had come back by a time had all gone by it.
    fn carried(&mut self) -> Option<f64> {
        let newest = self
            .peers
            .iter()
            .map(|p| p.newest)
            .filter(|t| !t.is_nil())
            .max()?;
        let mut best: Option<f64> = None;
        for span in SPANS {
            let Some((from, n)) = self.tick_at(newest - span) else {
                continue;
            };
            // A link's bytes written as of the tick: where a later tick
            // has taken its place in the history, or the peer came since,
            // the count is of later, and the bytes after it fewer. An echo
            // of a probe sent before the tick is of no bytes after it, so
            // each echo that counts arrived after the tick.
            let i = n as usize % HISTORY;
            let mut len = 0;
            for (k, p) in self.peers.iter().enumerate() {
                let start = p.history.get(i).map(|&h| count_at(p.written, h));
                for e in p.echoes.iter().flatten() {
                    let b = start.map_or(0, |s| e.before.saturating_sub(s));
                    if b > 0
                        && let Some(g) = self.gone.get_mut(len)
                    {
                        *g = (e.left, k, b);
                        len += 1;
                    }
                }
            }
            let Some(gone) = self.gone.get_mut(..len) else {
                continue;
            };
            gone.sort_unstable_by_key(|g| g.0);
            // Each link's bytes gone by a time are those before its latest
            // probe echoed by it: a link's probes leave in order, behind
            // ever more bytes.
            let mut upto = [0u64; MAX_PEERS];
            let mut bytes = 0u64;
            let mut most: Option<f64> = None;
            for &(left, k, b) in gone.iter() {
                let Some(u) = upto.get_mut(k) else { continue };
                if b > *u {
                    bytes += b - *u;
                    *u = b;
                }
                // The truth is what a second carries: bytes gone within less
                // than one are what one carried.
                let rate = bytes as f64 / (left - from).max(SECOND).as_secs_f64();
                most = Some(most.map_or(rate, |m| m.max(rate)));
            }
            if let Some(rate) = most.and_then(|m| self.counted(from, m)) {
                best = Some(best.map_or(rate, |b| b.max(rate)));
            }
        }
        best
    }

    /// A busy span back from the newest probe's send, `newest`, with the
    /// standing delay: its end, and the delay, where its queue held a data
    /// frame of ours all along, by the bytes that went in during it.
    fn busy_span(
        &self,
        newest: Option<Time>,
        standing: Option<Duration>,
    ) -> Option<(Time, Duration)> {
        let (newest, standing) = (newest?, standing?);
        let (to, total) = self.ledger_at(newest)?;
        let (from, before) = self.ledger_at(newest - STANDING)?;
        let span = to - from;
        let frame = self.data_frame.get();
        if frame <= 0.0 || span <= Duration::ZERO {
            return None;
        }
        let bytes = total.saturating_sub(before) as f64;
        if bytes / span.as_secs_f64() * standing.as_secs_f64() < frame {
            return None;
        }
        Some((to, standing))
    }

    /// Where the uplink never idled up to `to`, a busy span's end, as of
    /// `at`: the probes echoed in the last 3 s each waited the standing
    /// delay at least, as it is the least of their round trips less base,
    /// so each found that long of bytes queued, and one sent within that
    /// delay of the last kept the queue from emptying. From the tick before
    /// the first of them, the queue never emptied: that tick, and how long
    /// after it what was queued then had gone, if before `to`. From then to
    /// `to`, the uplink carried only what went in after the tick.
    fn drained(&self, at: Time, to: Time, standing: Duration) -> Option<(Time, Duration)> {
        let mut sends = [Time::NIL; WAITS];
        let mut n = 0;
        let waited = self
            .waits
            .iter()
            .filter(|(t, rtt)| !t.is_nil() && *t <= to && at - (*t + *rtt) <= STANDING);
        for &(t, _) in waited {
            if let Some(s) = sends.get_mut(n) {
                *s = t;
                n += 1;
            }
        }
        let sends = sends.get_mut(..n)?;
        sends.sort_unstable();
        let (from, _) = self.ledger_at(*sends.first()?)?;
        let mut last = from;
        for &t in sends.iter() {
            if t - last > standing {
                return None;
            }
            last = t;
        }
        if to - last > standing {
            return None;
        }
        // What was queued at the tick went before any probe sent since, and
        // so had gone by its echo: within its round trip and the time since
        // the tick. A peer that holds the echo only makes that longer, and
        // the bound looser.
        self.waits
            .iter()
            .filter(|(t, _)| !t.is_nil() && *t >= from)
            .map(|&(t, rtt)| rtt + (t - from))
            .min()
            .filter(|q| *q < to - from)
            .map(|q| (from, q))
    }

    /// A bound from above on the uplink, in link bytes a second, where it
    /// never idled from `from` to `to` and what was queued at `from` had
    /// gone `drained` after it: it carried no more than what went in
    /// meanwhile, as the ledger has it.
    fn upper_over(&self, from: Time, to: Time, drained: Duration) -> Option<f64> {
        let (start, before) = self.ledger_at(from).filter(|e| e.0 == from)?;
        let (_, total) = self.ledger_at(to)?;
        let bytes = total.saturating_sub(before) as f64;
        // A span's end moves back where the link with the newest echo goes.
        let time = to - start - drained;
        (time > Duration::ZERO).then(|| bytes / time.as_secs_f64())
    }

    /// The tracked peers' keys, sorted, for finding them by key: how many.
    fn sorted_keys(&mut self) -> usize {
        let mut n = 0;
        for (i, p) in self.peers.iter().enumerate() {
            if let (Some(k), Some(slot)) = (p.key, self.keys.get_mut(n)) {
                *slot = (k, i);
                n += 1;
            }
        }
        if let Some(keys) = self.keys.get_mut(..n) {
            keys.sort_unstable_by_key(|e| e.0);
        }
        n
    }

    fn tick(&mut self, at: Time, tick: &MeterTick) {
        self.ticked = true;
        self.link_total += self.link_tick;
        self.taken_total += self.taken_tick;
        self.link_tick = 0;
        self.taken_tick = 0;
        // A transport's holding is read a tick or more after the write it
        // holds, so the count only rises: what a late reading takes back
        // was counted once, and the count waits for the writes to pass it.
        let went = self
            .link_total
            .saturating_sub(self.dropped + self.unsent_sum);
        // Bytes taken before the first tick went in at no known time.
        let base = *self.sent_base.get_or_insert(went);
        self.sent_total = self.sent_total.max(went.saturating_sub(base));
        self.ticks_seen += 1;
        if let Some(e) = self.read_ledger.get_mut(self.ledger_next) {
            *e = (self.read_at, self.passed_total);
        }
        put(
            &mut self.ledger,
            &mut self.ledger_next,
            (at, self.sent_total),
        );
        self.ledger_len = (self.ledger_len + 1).min(LEDGER);
        let n = (self.ticks_seen - 1) as usize % HISTORY;
        let read_at = self.read_at;
        for p in self.peers.iter_mut().filter(|p| p.key.is_some()) {
            if let Some(h) = p.history.get_mut(n) {
                *h = p.written as u32;
            }
            if let Some(h) = p.passed_history.get_mut(n) {
                *h = p.passed as u32;
            }
            if let Some(w) = p.read_with_all.get_mut(n / 64) {
                let bit = 1u64 << (n % 64);
                if p.read && p.read_at == read_at {
                    *w |= bit;
                } else {
                    *w &= !bit;
                }
            }
        }
        let ratio = self.runner_ratio();
        self.held.age(at);
        self.data_frame.age(at);

        // Each link's new echo: how much of it had gone, and by when.
        let mut echoed = false;
        let mut probes = [(Time::NIL, Time::NIL, 0, 0); MAX_PEERS];
        let mut new = 0;
        for (peer, r) in tick.links.iter().take(MAX_PEERS) {
            let Some(r) = r.as_ref() else { continue };
            let Some(k) = self.peers.iter().position(|p| p.key == Some(*peer)) else {
                continue;
            };
            let Some(p) = self.peers.get_mut(k) else {
                continue;
            };
            if !p.last_echo.is_nil() && r.at <= p.last_echo {
                continue;
            }
            p.last_echo = r.at;
            let e = Echo {
                sent: r.at - r.rtt,
                before: p
                    .written
                    .saturating_sub(r.written_since.saturating_add(r.in_flight)),
                left: r.at,
            };
            // An echo out of order, as a peer may send one, is of fewer
            // bytes and a later arrival: it only lowers a bound.
            p.newest = p.newest.max(e.sent);
            p.shown = p.shown.max(e.before);
            put(&mut p.echoes, &mut p.next_echo, Some(e));
            echoed = true;
            put(&mut self.waits, &mut self.next_wait, (e.sent, r.rtt));
            if let Some(slot) = probes.get_mut(new) {
                *slot = (e.sent, e.left, k, e.before);
                new += 1;
            }
        }
        if echoed {
            let mut best = self.carried();
            for &(sent, left, k, before) in probes.iter().take(new) {
                let total = [
                    self.passed_at(sent).map(|e| e.1),
                    self.passed_ahead(k, before),
                ]
                .into_iter()
                .flatten()
                .max();
                if let Some(c) = total.and_then(|t| self.confirmed(t, sent, left)) {
                    best = Some(best.map_or(c, |b| b.max(c)));
                }
            }
            if let Some(b) = best {
                self.fresh = Some(ratio * b);
                self.held.add(at, ratio * b);
            }
        }

        // What each link holds back.
        let frame = self.data_frame.get();
        let keys = self.sorted_keys();
        let mut runner = [0u64; MAX_PEERS];
        if self.queue_on_links
            && let Some(keys) = self.keys.get(..keys)
        {
            for c in tick.channels.iter().take(MAX_CHANNELS) {
                if let Ok(k) = keys.binary_search_by_key(&c.peer, |e| e.0)
                    && let Some(&(_, slot)) = keys.get(k)
                    && let Some(q) = runner.get_mut(slot)
                {
                    *q += c.queued_push_bytes + c.queued_answer_bytes;
                }
            }
        }
        // Every peer's link is in the tick's.
        for (peer, r) in tick.links.iter().take(MAX_PEERS) {
            let Some(p) = self.find(*peer) else { continue };
            // Its probes: each waited its least round trip of 3 s less its
            // base at least, behind that long of the link's rate.
            p.queued = r.as_ref().is_some_and(|r| {
                let (Some(m), Some(b), Some(rate)) = (r.recent_min, r.base, r.rate) else {
                    return false;
                };
                at - r.at <= STANDING
                    && (m - b).max(Duration::ZERO).as_secs_f64() * rate as f64 >= frame
            });
        }
        // Its echoes: a data frame or more written 3 s ago or more that no
        // echo has shown gone. A peer can hold an echo back, never send it
        // early, so it can only make this show.
        let then = self
            .tick_at(at - STANDING)
            .filter(|(t, _)| *t <= at - STANDING)
            .map(|(_, n)| n as usize % HISTORY);
        for (p, q) in self.peers.iter_mut().zip(runner) {
            let unshown = then
                .and_then(|i| p.history.get(i))
                .map_or(0, |&w| count_at(p.written, w).saturating_sub(p.shown));
            if frame > 0.0 && (q as f64 >= frame || unshown as f64 >= frame) {
                p.queued = true;
            }
        }
        let holds = |p: &Peer| {
            p.key.is_some()
                && if p.read {
                    p.unsent as f64 >= frame
                } else {
                    p.queued
                }
        };
        // Two links or more holding a data frame back all along.
        let backed = frame > 0.0 && self.peers.iter().filter(|p| holds(p)).count() >= 2;
        if !backed {
            self.held_back_since = Time::NIL;
        } else if self.held_back_since.is_nil() {
            self.held_back_since = at;
        }
        if !self.held_back_since.is_nil() && at - self.held_back_since >= STANDING {
            for p in self.peers.iter_mut().filter(|p| holds(p)) {
                p.backed_at = at;
            }
        }

        // A busy span: its capacity, the newest of the links' own counts,
        // adds to the held evidence, which goes where its bound from above
        // says the uplink carries less; that bound judges the bounds of
        // spans that start before it too.
        let (newest, standing) = delays(at, tick);
        self.busy = None;
        if let Some((to, standing)) = self.busy_span(newest, standing) {
            for (peer, r) in tick.links.iter().take(MAX_PEERS) {
                if r.as_ref().is_some_and(|r| at - r.at <= STANDING)
                    && let Some(p) = self.find(*peer)
                {
                    p.busy_at = at;
                }
            }
            // Busy spans whose never-idle stretches overlap make a busy
            // period that never idled either: what was queued at its start
            // had gone when its first span's had.
            let drained = self.drained(at, to, standing);
            match drained {
                Some((f, _)) if !self.period_from.is_nil() && f <= self.period_to => {}
                Some((f, d)) => {
                    self.period_from = f;
                    self.period_drained = d;
                }
                None => self.period_from = Time::NIL,
            }
            self.period_to = to + standing;
            let period = (!self.period_from.is_nil())
                .then(|| self.upper_over(self.period_from, to, self.period_drained))
                .flatten();
            let upper = [drained.and_then(|(f, d)| self.upper_over(f, to, d)), period]
                .into_iter()
                .flatten()
                .reduce(f64::min)
                .map(|u| ratio * u);
            self.full_from = to;
            self.upper = upper.unwrap_or(f64::INFINITY);
            if let Some(capacity) = self.fresh {
                if self.held.get() > self.upper {
                    self.held.set(at, capacity);
                } else {
                    self.held.add(at, capacity);
                }
                self.busy = Some(capacity);
            }
        }

        // Full, while the links that showed it are here (a peer that goes
        // takes its marks) and their evidence stands.
        let stands = |t: Time| at - t < HOLD;
        let busy_shown = self.peers.iter().any(|p| stands(p.busy_at));
        let backed_shown = self.peers.iter().filter(|p| stands(p.backed_at)).count() >= 2;
        self.full = busy_shown || backed_shown;
        if !busy_shown {
            self.full_from = Time::NIL;
            self.upper = f64::INFINITY;
            self.period_from = Time::NIL;
        }

        self.reports(at, tick);
        self.dispersion_now = self.dispersion(at);

        // A copy of each swarm at its rate since its first chunk, once
        // that spans longer than the last two seconds its `stream_rate` is
        // of; sooner, the two are of the same chunks.
        self.prior = tick
            .swarms
            .iter()
            .take(MAX_SWARMS)
            .map(|s| match s.early_rate {
                Some(r) if s.elapsed > STREAM_RATE_SPAN => r,
                _ => s.stream_rate,
            } * f64::from(s.streams))
            .filter(|r| r.is_finite() && *r > 0.0)
            .sum();
    }

    /// For study: each child's figure of this half of its evidence's life
    /// and of the one before.
    pub fn child_figures(&self, _at: Time) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.peers
            .iter()
            .filter(|p| p.key.is_some() && p.figure.get() > 0.0)
            .map(|p| (p.figure.now, p.figure.before))
    }

    /// The reading and what made it, for study: the held evidence, the
    /// prior, and the busy span's capacity.
    pub fn parts(&self) -> Parts {
        Parts {
            held: self.held.get(),
            prior: self.prior,
            busy: self.busy,
            ceiling: self.full,
            dispersion: self.dispersion_now,
            sent_peak: self.fresh.unwrap_or(0.0),
        }
    }
}

/// The newest probe's send, of the links echoed in the last second, and
/// the standing delay: the least over links echoed in the standing span of
/// their least round trip over it, each less the link's base.
fn delays(at: Time, tick: &MeterTick) -> (Option<Time>, Option<Duration>) {
    let mut newest: Option<Time> = None;
    let mut standing: Option<Duration> = None;
    for r in tick
        .links
        .iter()
        .take(MAX_PEERS)
        .filter_map(|(_, r)| r.as_ref())
    {
        if at - r.at <= SECOND {
            let sent = r.at - r.rtt;
            newest = Some(newest.map_or(sent, |x| x.max(sent)));
        }
        let Some(base) = r.base else { continue };
        if let Some(m) = r.recent_min.filter(|_| at - r.at <= STANDING) {
            let d = (m - base).max(Duration::ZERO);
            standing = Some(standing.map_or(d, |x| x.min(d)));
        }
    }
    (newest, standing)
}

/// Writes `v` at a ring's `next` slot and moves `next` on.
fn put<T, const N: usize>(ring: &mut [T; N], next: &mut usize, v: T) {
    if let Some(slot) = ring.get_mut(*next) {
        *slot = v;
    }
    *next = (*next + 1) % N;
}

impl CandidateMeter for Meter {
    fn input(&mut self, at: Time, input: &Delivered) {
        match input.get() {
            MeterInput::PeerAdded(peer) => self.add(*peer),
            MeterInput::PeerRemoved { peer, .. } => self.remove(*peer),
            MeterInput::Link { peer, kind } => {
                if let Some(p) = self.find(*peer) {
                    p.data_channel = *kind == MeterLinkKind::DataChannel;
                }
            }
            MeterInput::Taken {
                peer,
                class,
                bytes,
                swarm,
                unit,
            } => {
                self.taken_tick += bytes;
                if matches!(class, Class::Push | Class::Answer) {
                    self.data_frame.add(at, *bytes as f64);
                }
                if let (Class::Push, Some(swarm), Some(unit)) = (class, swarm, unit) {
                    self.pushed(at, *peer, *swarm, *unit, *bytes);
                }
            }
            MeterInput::LinkWritten { peer, bytes } => {
                self.link_tick += bytes;
                if let Some(p) = self.find(*peer) {
                    p.written += bytes;
                }
            }
            MeterInput::Queued { budget, .. } => self.queue_on_links = !*budget,
            MeterInput::Unsent { peer, bytes } => self.unsent(at, *peer, *bytes),
            MeterInput::Tick(t) => self.tick(at, t),
            _ => {}
        }
    }

    fn reading(&mut self, _at: Time) -> Option<f64> {
        let r = self.held.get().max(self.dispersion_now.unwrap_or(0.0));
        let r = if self.full { r } else { r.max(self.prior) };
        (self.ticked && r.is_finite()).then_some(r.max(1.0))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::*;
    use crate::candidate_meter::input::{ChannelFacts, MeterTick, SwarmFacts};
    use crate::{PushReadReport, ReadUnit, SeedAllocation};
    use strims_base::path::PathReading;

    fn feed(m: &mut Meter, at: Time, input: MeterInput) {
        m.input(at, &Delivered::new(input).unwrap());
    }

    fn ms(n: i64) -> Time {
        Time::from_unix_nanos(1_000_000_000_000) + Duration::from_millis(n)
    }

    fn d(n: i64) -> Duration {
        Duration::from_millis(n)
    }

    fn read(m: &mut Meter, at: Time) -> f64 {
        m.reading(at).unwrap()
    }

    fn full_tick(
        links: Vec<(PeerKey, Option<PathReading>)>,
        reports: Vec<PushReadReport>,
        swarms: Vec<SwarmFacts>,
        channels: Vec<ChannelFacts>,
    ) -> MeterInput {
        MeterInput::Tick(Box::new(MeterTick {
            links,
            reports,
            hint: None,
            reads_unsent: true,
            swarms,
            channels,
        }))
    }

    fn tick(reports: Vec<PushReadReport>) -> MeterInput {
        full_tick(Vec::new(), reports, Vec::new(), Vec::new())
    }

    fn links_tick(links: Vec<(PeerKey, Option<PathReading>)>) -> MeterInput {
        full_tick(links, Vec::new(), Vec::new(), Vec::new())
    }

    fn swarm_tick(links: Vec<(PeerKey, Option<PathReading>)>, swarm: SwarmFacts) -> MeterInput {
        full_tick(links, Vec::new(), vec![swarm], Vec::new())
    }

    /// A swarm whose copy costs `rate` a second, from its first chunk
    /// `elapsed` ago.
    fn swarm(s: SwarmKey, rate: f64) -> SwarmFacts {
        SwarmFacts {
            swarm: s,
            seed: false,
            allocation: SeedAllocation::Admission,
            pinned: false,
            streams: 1,
            stream_rate: rate,
            early_rate: Some(rate),
            elapsed: Duration::from_secs(60),
            neighbours: 2,
            budget: None,
            children: vec![0],
            interior: None,
            parents: vec![None],
            committed: 0.0,
        }
    }

    fn link(at: Time, rtt_ms: i64, min_ms: i64) -> Option<PathReading> {
        Some(PathReading {
            samples: 10,
            at,
            rtt: d(rtt_ms),
            base: Some(d(50)),
            recent_min: Some(d(min_ms)),
            in_flight: 0,
            rate: None,
            queued: None,
            written_since: 0,
        })
    }

    /// An echo arriving at `at` after `rtt_ms`, of a probe `in_flight`
    /// bytes were written after.
    fn echo(at: Time, rtt_ms: i64, in_flight: u64) -> Option<PathReading> {
        Some(PathReading {
            samples: 10,
            at,
            rtt: d(rtt_ms),
            base: Some(d(50)),
            recent_min: Some(d(rtt_ms)),
            in_flight,
            rate: None,
            queued: None,
            written_since: 0,
        })
    }

    fn write_as(m: &mut Meter, at: Time, peer: PeerKey, class: Class, bytes: u64) {
        feed(
            m,
            at,
            MeterInput::Taken {
                peer,
                class,
                bytes,
                swarm: None,
                unit: None,
            },
        );
        feed(m, at, MeterInput::LinkWritten { peer, bytes });
    }

    fn write(m: &mut Meter, at: Time, peer: PeerKey, bytes: u64) {
        write_as(m, at, peer, Class::Answer, bytes);
    }

    /// A frame of `unit` pushed to `peer`.
    fn push(m: &mut Meter, at: Time, peer: PeerKey, s: SwarmKey, unit: u32, bytes: u64) {
        feed(
            m,
            at,
            MeterInput::Taken {
                peer,
                class: Class::Push,
                bytes,
                swarm: Some(s),
                unit: Some(unit),
            },
        );
        feed(m, at, MeterInput::LinkWritten { peer, bytes });
    }

    fn report(
        peer: PeerKey,
        s: SwarmKey,
        at: Time,
        unit: u32,
        bytes: u32,
        span: Duration,
    ) -> PushReadReport {
        PushReadReport {
            peer,
            swarm: s,
            at,
            units: [
                Some(ReadUnit {
                    bin: strims_binmap::Bin::new(0, u64::from(unit)),
                    bytes,
                    span,
                }),
                None,
            ],
        }
    }

    fn add(m: &mut Meter, at: Time, peer: PeerKey, kind: MeterLinkKind) {
        feed(m, at, MeterInput::PeerAdded(peer));
        feed(m, at, MeterInput::Link { peer, kind });
    }

    /// Links that share an uplink, each given `share` bytes a 100 ms tick
    /// (a fair queue). Each link is probed every 200 ms behind its bytes;
    /// an echo comes 50 ms after its probe leaves. A link `read` has its
    /// transport's holding read each tick; one `inflating` reports a base
    /// as long as its least round trip of 3 s, as a peer that held its
    /// earlier echoes would, so its probes show no wait.
    struct Model {
        links: Vec<ModelLink>,
        ticks: u64,
        /// Links outside the model, with their readings, in every tick.
        extra: Vec<(PeerKey, Option<PathReading>)>,
        /// The links of the latest tick.
        last: Vec<(PeerKey, Option<PathReading>)>,
    }

    struct ModelLink {
        peer: PeerKey,
        share: u64,
        read: bool,
        /// Read, its transport passes all on at once, to a queue below it.
        passes: bool,
        inflating: bool,
        written: u64,
        sent: u64,
        /// Probes not gone: their send, and the bytes written before them.
        waiting: Vec<(Time, u64)>,
        /// Echoes: the probe's send, the bytes before it, the arrival.
        echoes: Vec<(Time, u64, Time)>,
    }

    impl Model {
        fn new(peers: &[PeerKey], share: u64, read: bool, inflating: bool) -> Model {
            Model {
                links: peers
                    .iter()
                    .map(|&peer| ModelLink {
                        peer,
                        share,
                        read,
                        passes: false,
                        inflating,
                        written: 0,
                        sent: 0,
                        waiting: Vec::new(),
                        echoes: Vec::new(),
                    })
                    .collect(),
                ticks: 0,
                extra: Vec::new(),
                last: Vec::new(),
            }
        }

        fn wrote(&mut self, peer: PeerKey, bytes: u64) {
            for l in self.links.iter_mut().filter(|l| l.peer == peer) {
                l.written += bytes;
            }
        }

        fn write(&mut self, m: &mut Meter, at: Time, peer: PeerKey, class: Class, bytes: u64) {
            write_as(m, at, peer, class, bytes);
            self.wrote(peer, bytes);
        }

        fn push(
            &mut self,
            m: &mut Meter,
            at: Time,
            peer: PeerKey,
            s: SwarmKey,
            unit: u32,
            bytes: u64,
        ) {
            push(m, at, peer, s, unit, bytes);
            self.wrote(peer, bytes);
        }

        /// The uplink's 100 ms to `at`, then the tick, with `reports`,
        /// `swarms` and `channels`.
        fn tick(
            &mut self,
            m: &mut Meter,
            at: Time,
            reports: Vec<PushReadReport>,
            swarms: Vec<SwarmFacts>,
            channels: Vec<ChannelFacts>,
        ) {
            let probe = self.ticks.is_multiple_of(2);
            self.ticks += 1;
            let mut links = Vec::new();
            for l in &mut self.links {
                let was = l.sent;
                l.sent = l.written.min(l.sent + l.share);
                let mut kept = Vec::new();
                for &(s, before) in &l.waiting {
                    if l.sent >= before {
                        let frac =
                            (before.saturating_sub(was)) as i64 * 100 / l.share.max(1) as i64;
                        let left = (at - d(100) + d(frac)).max(s);
                        l.echoes.push((s, before, left + d(50)));
                    } else {
                        kept.push((s, before));
                    }
                }
                l.waiting = kept;
                if probe {
                    if l.written <= l.sent {
                        l.echoes.push((at, l.written, at + d(50)));
                    } else {
                        l.waiting.push((at, l.written));
                    }
                }
                let seen: Vec<_> = l.echoes.iter().filter(|e| e.2 <= at).copied().collect();
                let reading = seen
                    .iter()
                    .max_by_key(|e| e.2)
                    .map(|&(s, before, arrived)| {
                        let rtt = arrived - s;
                        let recent = seen
                            .iter()
                            .filter(|e| at - e.2 < Duration::from_secs(3))
                            .map(|e| e.2 - e.0)
                            .min()
                            .unwrap_or(rtt);
                        let least = seen.iter().map(|e| e.2 - e.0).min().unwrap_or(rtt);
                        PathReading {
                            samples: seen.len() as u64,
                            at: arrived,
                            rtt,
                            base: Some(if l.inflating { recent } else { least }),
                            recent_min: Some(recent),
                            in_flight: l.written - before,
                            rate: None,
                            queued: None,
                            written_since: 0,
                        }
                    });
                if l.read {
                    feed(
                        m,
                        at,
                        MeterInput::Unsent {
                            peer: l.peer,
                            bytes: Some(if l.passes { 0 } else { l.written - l.sent }),
                        },
                    );
                }
                links.push((l.peer, reading));
            }
            links.extend(self.extra.iter().copied());
            self.last.clone_from(&links);
            feed(m, at, full_tick(links, reports, swarms, channels));
        }
    }

    #[test]
    fn reads_what_echoes_show_gone() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        for i in 0..40 {
            let at = ms(i * 100);
            write(&mut m, at, a, 10_000);
            // An echo a tick, of a probe sent 50 ms ago, before this tick's
            // write.
            feed(&mut m, at, links_tick(vec![(a, echo(at, 50, 10_000))]));
        }
        // 100 kB/s, short of it by the time from the last echoed probe's
        // leaving to its echo.
        let r = read(&mut m, ms(3900));
        assert!(r > 95_000.0 && r <= 100_000.0, "{r}");
    }

    #[test]
    fn a_burst_reads_only_once_echoed() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        // 100 kB at 150 ms, into an uplink of 10 kB/s: a probe sent at 1 s
        // waits behind it until 10.15 s.
        for i in 0..=110 {
            let at = ms(i * 100);
            if i == 2 {
                write(&mut m, ms(150), a, 100_000);
            }
            // Probes sent before the burst come back at once; one sent
            // after it, at 1 s, at 10.2 s.
            let reading = if at < ms(200) {
                echo(at, 50, 0)
            } else if at < ms(10_200) {
                echo(ms(100), 50, 0)
            } else {
                echo(ms(10_200), 9_200, 0)
            };
            feed(&mut m, at, links_tick(vec![(a, reading)]));
            let r = read(&mut m, at);
            assert!(r <= 10_000.0, "{i}: {r}");
        }
        let r = read(&mut m, ms(11_000));
        assert!(r > 9_000.0, "{r}");
    }

    #[test]
    fn a_burst_a_transport_holds_counts_once_read_passed_on() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        feed(&mut m, ms(0), MeterInput::PeerAdded(b));
        // 100 kB at 150 ms into a's transport, which passes it on at the
        // uplink's 10 kB/s; b's probes come back at once all along.
        for i in 0..=60 {
            let at = ms(i * 100);
            if i == 2 {
                write(&mut m, ms(150), a, 100_000);
            }
            feed(
                &mut m,
                at,
                links_tick(vec![(a, None), (b, echo(at, 50, 0))]),
            );
            let r = read(&mut m, at);
            assert!(r <= 10_000.0, "{i}: {r}");
            // The transports are read a little after the tick.
            let read = at + d(11);
            let held = if i < 2 {
                0
            } else {
                100_000u64.saturating_sub(10 * (i * 100 + 11 - 150) as u64)
            };
            for (p, bytes) in [(a, held), (b, 0)] {
                feed(
                    &mut m,
                    read,
                    MeterInput::Unsent {
                        peer: p,
                        bytes: Some(bytes),
                    },
                );
            }
        }
        let r = read(&mut m, ms(6_000));
        assert!(r > 9_000.0, "{r}");
    }

    #[test]
    fn a_standing_queue_of_our_data_reads_what_left() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut m = Meter::new();
        // A 20 kB/s uplink whose queue holds 300 ms of the node's bytes
        // from 1 s on.
        let mut model = Model::new(&[a, b], 1_000, false, false);
        for &p in &[a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
        }
        for i in 0..100 {
            let at = ms(i * 100);
            for &p in &[a, b] {
                if i == 10 {
                    model.write(&mut m, at, p, Class::Answer, 3_000);
                }
                model.write(&mut m, at, p, Class::Answer, 1_000);
            }
            model.tick(&mut m, at, Vec::new(), Vec::new(), Vec::new());
        }
        let r = read(&mut m, ms(9_900));
        assert!(r > 18_000.0 && r <= 20_000.0, "{r}");
        assert!(m.parts().busy.is_some());
    }

    #[test]
    fn one_child_moves_nothing_two_agree() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let kids = [peers.insert(()), peers.insert(()), peers.insert(())];
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        for &k in &kids {
            add(&mut m, ms(0), k, MeterLinkKind::DataChannel);
            for _ in 0..3 {
                push(&mut m, ms(0), k, s, 7, 4_000);
            }
        }
        // A liar alone: 8000 B in 1 ms.
        feed(
            &mut m,
            ms(100),
            tick(vec![report(kids[0], s, ms(100), 7, 12_000, d(1))]),
        );
        assert!(read(&mut m, ms(100)) < 10_000.0);
        // Two honest children at 8000 B in 10 ms and 20 ms: the median of
        // the three.
        feed(
            &mut m,
            ms(200),
            tick(vec![
                report(kids[1], s, ms(200), 7, 12_000, d(10)),
                report(kids[2], s, ms(200), 7, 12_000, d(20)),
            ]),
        );
        let r = read(&mut m, ms(200));
        assert!((r - 800_000.0).abs() < 1.0, "{r}");
    }

    /// Children that each pushed 3 frames of 4000 B report spans: half of
    /// them lie, at 1 ms. Returns the reading.
    fn children_reading(spans: &[i64], kinds: &[MeterLinkKind], bytes: u32) -> f64 {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        let mut reports = Vec::new();
        for (&span, &kind) in spans.iter().zip(kinds) {
            let k = peers.insert(());
            add(&mut m, ms(0), k, kind);
            for _ in 0..3 {
                push(&mut m, ms(0), k, s, 7, 4_000);
            }
            reports.push(report(k, s, ms(100), 7, bytes, d(span)));
        }
        feed(&mut m, ms(100), tick(reports));
        read(&mut m, ms(100))
    }

    #[test]
    fn half_the_children_lying_move_nothing() {
        // Two honest children, at 8000 B in 20 ms and in 10 ms, and two
        // that claim 1 ms: the lower median is the higher honest figure.
        let dc = [MeterLinkKind::DataChannel; 4];
        let r = children_reading(&[20, 10, 1, 1], &dc, 12_000);
        assert!((r - 800_000.0).abs() < 1.0, "{r}");
    }

    #[test]
    fn children_count_only_on_data_channels_and_for_what_we_pushed() {
        let dc = [MeterLinkKind::DataChannel; 2];
        assert!((children_reading(&[10, 10], &dc, 12_000) - 800_000.0).abs() < 1.0);
        // A stream's read takes whatever has arrived.
        let tcp = [MeterLinkKind::Tcp; 2];
        assert_eq!(children_reading(&[10, 10], &tcp, 12_000), 1.0);
        // Bytes that aren't what we pushed are of some other unit.
        assert_eq!(children_reading(&[10, 10], &dc, 11_000), 1.0);
    }

    /// Two data-channel children of frames written `apart_ms` apart, each
    /// reporting a span of `span_ms`.
    fn spread_reading(apart_ms: i64, span_ms: i64) -> f64 {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        let mut reports = Vec::new();
        for _ in 0..2 {
            let k = peers.insert(());
            add(&mut m, ms(0), k, MeterLinkKind::DataChannel);
            push(&mut m, ms(0), k, s, 7, 4_000);
            push(&mut m, ms(apart_ms), k, s, 7, 4_000);
            reports.push(report(k, s, ms(100), 7, 8_000, d(span_ms)));
        }
        feed(&mut m, ms(100), tick(reports));
        read(&mut m, ms(100))
    }

    #[test]
    fn a_unit_written_within_its_span_counts() {
        // Written over 4 ms, read over 10: 4000 B in 10 ms.
        let r = spread_reading(4, 10);
        assert!((r - 400_000.0).abs() < 1.0, "{r}");
        // Written over 12 ms, read over 10: the path bunched them.
        assert_eq!(spread_reading(12, 10), 1.0);
    }

    /// One read link, 10 kB/s of writes the transport passes at once, to
    /// 19.4 s; a 50 kB burst at 19.5 s that the transport passes at 10 kB/s,
    /// with the probe sent at 20 s behind it, gone at 24.5 s and echoed on
    /// arrival at 24.55 s. `liar`: the peer held every earlier echo 30 s, so
    /// its base is this echo's round trip. The readings from the burst on.
    fn burst_behind_held_echoes(liar: bool) -> Vec<f64> {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        let mut written = 0u64;
        let mut held = 0u64;
        let mut readings = Vec::new();
        let mut last: Option<PathReading> = None;
        for i in 0..3_000 {
            let t = i * 100;
            let at = ms(t);
            let w = match t {
                ..19_500 => 1_000,
                19_500 => 50_000,
                _ => 0,
            };
            if w > 0 {
                write(&mut m, at, a, w);
                written += w;
                held += w;
            }
            held = held.saturating_sub(1_000);
            feed(
                &mut m,
                at,
                MeterInput::Unsent {
                    peer: a,
                    bytes: Some(held),
                },
            );
            // Probes sent after the burst wait behind it; the first, at
            // 20 s, comes back at 24.55 s.
            if t <= 19_500 {
                last = Some(if liar {
                    // Every byte written in the 30 s since its probe.
                    PathReading {
                        samples: 10,
                        at,
                        rtt: d(30_000),
                        base: Some(d(30_000)),
                        recent_min: Some(d(30_000)),
                        in_flight: written,
                        rate: Some(10_000),
                        queued: None,
                        written_since: 0,
                    }
                } else {
                    PathReading {
                        samples: 10,
                        at,
                        rtt: d(50),
                        base: Some(d(50)),
                        recent_min: Some(d(50)),
                        in_flight: w,
                        rate: Some(10_000),
                        queued: None,
                        written_since: 0,
                    }
                });
            } else if t == 24_600 {
                let rtt = d(4_550);
                last = Some(PathReading {
                    samples: 11,
                    at: ms(24_550),
                    rtt,
                    base: Some(if liar { rtt } else { d(50) }),
                    recent_min: Some(rtt),
                    in_flight: 0,
                    rate: Some(10_000),
                    queued: None,
                    written_since: 0,
                });
            }
            feed(&mut m, at, links_tick(vec![(a, last)]));
            if t >= 19_500 {
                readings.push(read(&mut m, at));
            }
        }
        readings
    }

    #[test]
    fn a_peer_that_held_its_echoes_lifts_nothing() {
        let honest = burst_behind_held_echoes(false);
        let liar = burst_behind_held_echoes(true);
        for (h, l) in honest.iter().zip(&liar) {
            assert!(*h <= 10_000.0 && *l <= 10_000.0, "{h} {l}");
        }
        // 52 kB gone over the 5.55 s to the echo.
        let end = *honest.last().unwrap();
        assert!(end > 9_000.0, "{end}");
        assert!(*liar.last().unwrap() <= end);
    }

    /// Two unread links that each wait on the uplink, while both peers
    /// hide their probes' waits; the runner holds `queued` for each, and
    /// says all it queues waits on links where `on_links`. The readings,
    /// a tick a 100 ms for 5 s, under a prior of 1 MB/s.
    fn hidden_waits(queued: u64, on_links: bool) -> Vec<f64> {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        let mut model = Model::new(&[a, b], 500, false, true);
        for &p in &[a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
        }
        feed(
            &mut m,
            ms(0),
            MeterInput::Queued {
                backlog: true,
                budget: !on_links,
                pushes: false,
            },
        );
        let mut readings = Vec::new();
        for i in 0..50 {
            let at = ms(i * 100);
            for &p in &[a, b] {
                model.write(&mut m, at, p, Class::Answer, 1_000);
            }
            let channels = [a, b]
                .map(|peer| ChannelFacts {
                    peer,
                    swarm: s,
                    takes: 0,
                    gives: 0,
                    queued_push_bytes: 0,
                    queued_answer_bytes: queued,
                })
                .to_vec();
            model.tick(&mut m, at, Vec::new(), vec![swarm(s, 1e6)], channels);
            readings.push(read(&mut m, at));
        }
        readings
    }

    #[test]
    fn peers_hiding_their_waits_hide_no_full_uplink() {
        // The runner holds 20 kB for each that their links won't take: in
        // 3 s the uplink shows full, and the prior goes.
        let r = hidden_waits(20_000, true);
        assert_eq!(r[25], 1e6);
        assert!(r[31] < 20_000.0, "{}", r[31]);
        // What waits on the runner's own budget, or less than a frame, says
        // nothing of the links.
        assert!(hidden_waits(20_000, false).iter().all(|r| *r == 1e6));
        assert!(hidden_waits(500, true).iter().all(|r| *r == 1e6));
    }

    #[test]
    fn lying_children_lift_until_the_node_fills_and_go_with_it() {
        // The transports read: they hold a frame back from 10 s, and the
        // uplink shows full 3 s on.
        lying_children(true, 130);
        // Not read, and taking all: the queue's wait grows a second a
        // second from 10 s, passes 3 s at 13 s, a frame written then waits
        // 3 s unshown, and the uplink shows full 3 s on.
        lying_children(false, 195);
    }

    /// Two children on a 10 kB/s uplink, each link given half, that claim
    /// each unit's second frame came 1 ms after the first and hide their
    /// probes' waits. Their units are under the uplink to 10 s, then twice
    /// it; they leave at 25 s. The reading is the node's own from tick
    /// `capped` on.
    fn lying_children(read_links: bool, capped: u32) {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let kids = [peers.insert(()), peers.insert(())];
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        let mut model = Model::new(&kids, 500, read_links, true);
        for &k in &kids {
            add(&mut m, ms(0), k, MeterLinkKind::DataChannel);
        }
        let prior = swarm(s, 3_000.0);
        for i in 0..300u32 {
            let at = ms(i64::from(i) * 100);
            if i == 250 {
                for &k in &kids {
                    feed(&mut m, at, MeterInput::PeerRemoved { peer: k, clock: at });
                }
                model.links.clear();
            }
            // Two frames a unit, of 100 B to 10 s, under the uplink; then of
            // 500 B, twice what each link is given.
            let frame = if i < 100 { 100 } else { 500 };
            let mut reports = Vec::new();
            if i < 250 {
                for &k in &kids {
                    model.push(&mut m, at, k, s, i, frame);
                    model.push(&mut m, at, k, s, i, frame);
                    if i > 0 {
                        let last = if i == 100 { 100 } else { frame };
                        reports.push(report(k, s, at, i - 1, 2 * last as u32, d(1)));
                    }
                }
            }
            model.tick(&mut m, at, reports, vec![prior.clone()], Vec::new());
            let r = read(&mut m, at);
            match i {
                // The lie lifts the reading: 100 B in 1 ms.
                99 => assert!(r > 50_000.0, "{i}: {r}"),
                // Both links have held a frame back all through 3 s: the
                // node's own evidence caps it.
                _ if (capped..250).contains(&i) => assert!(r <= 10_000.0, "{i}: {r}"),
                // Gone with them, prior and all.
                250.. => {
                    assert!(m.parts().dispersion.is_none());
                    assert!((3_000.0..=10_000.0).contains(&r), "{i}: {r}");
                }
                _ => {}
            }
        }
    }

    #[test]
    fn lying_children_leave_nothing_behind() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let kids = [peers.insert(()), peers.insert(())];
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        for &k in &kids {
            add(&mut m, ms(0), k, MeterLinkKind::DataChannel);
            for _ in 0..4 {
                push(&mut m, ms(0), k, s, 7, 16_000);
            }
        }
        let prior = swarm(s, 50_000.0);
        feed(&mut m, ms(50), swarm_tick(Vec::new(), prior.clone()));
        assert_eq!(read(&mut m, ms(50)), 50_000.0);
        let reports = kids
            .map(|k| report(k, s, ms(100), 7, 64_000, d(1)))
            .to_vec();
        feed(
            &mut m,
            ms(100),
            full_tick(Vec::new(), reports, vec![prior.clone()], Vec::new()),
        );
        assert!(read(&mut m, ms(100)) > 1e7);
        for &k in &kids {
            feed(
                &mut m,
                ms(150),
                MeterInput::PeerRemoved {
                    peer: k,
                    clock: ms(150),
                },
            );
        }
        feed(&mut m, ms(200), swarm_tick(Vec::new(), prior));
        assert_eq!(read(&mut m, ms(200)), 50_000.0);
    }

    /// Two unread links whose probes have stood 200 ms over base at
    /// 50 kB/s, 10 kB ahead of each, since 0 s: the readings at the ticks
    /// `ticks` gives, under a prior of 200 kB/s. `gone` of them leave at
    /// 4 s; where none do, their probes are back to base from 4 s.
    fn slow_links(gone: usize, ticks: &[i64]) -> Vec<f64> {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        for &p in &[a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
        }
        write(&mut m, ms(0), a, 4_000);
        let probe = |at: Time, min| {
            Some(PathReading {
                samples: 10,
                at,
                rtt: d(min),
                base: Some(d(50)),
                recent_min: Some(d(min)),
                in_flight: 0,
                rate: Some(50_000),
                queued: None,
                written_since: 0,
            })
        };
        let mut readings = Vec::new();
        let last = *ticks.iter().max().unwrap();
        for i in 0..=last {
            let at = ms(i * 100);
            if i == 40 {
                for &p in [a, b].iter().take(gone) {
                    feed(&mut m, at, MeterInput::PeerRemoved { peer: p, clock: at });
                }
            }
            let min = if i < 40 || gone > 0 { 250 } else { 50 };
            let links = [a, b]
                .into_iter()
                .skip(if i < 40 { 0 } else { gone })
                .map(|p| (p, probe(at, min)))
                .collect();
            feed(&mut m, at, swarm_tick(links, swarm(s, 200_000.0)));
            if ticks.contains(&i) {
                readings.push(read(&mut m, at));
            }
        }
        readings
    }

    #[test]
    fn slow_links_end_the_prior_only_while_they_stay() {
        let r = slow_links(2, &[29, 31, 39, 40, 100]);
        assert_eq!(r[0], 200_000.0);
        assert!(r[1] < 200_000.0 && r[2] < 200_000.0, "{r:?}");
        assert_eq!(r[3], 200_000.0);
        assert_eq!(r[4], 200_000.0);
        // One left, the other still slow: one link moves nothing.
        assert_eq!(slow_links(1, &[40, 100]), vec![200_000.0; 2]);
    }

    #[test]
    fn a_full_uplink_stands_for_its_evidence_lifetime() {
        // The links held back last at 3.9 s.
        let r = slow_links(0, &[3_000, 6_000, 6_038, 6_040]);
        assert!(
            r[0] < 200_000.0 && r[1] < 200_000.0 && r[2] < 200_000.0,
            "{r:?}"
        );
        assert_eq!(r[3], 200_000.0);
    }

    #[test]
    fn one_link_holding_back_ends_nothing() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        for &p in &[a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
        }
        write(&mut m, ms(0), a, 4_000);
        // a holds a frame back alone to 4 s, then b alone to 8 s.
        for i in 0..100 {
            let at = ms(i * 100);
            let (ha, hb) = match i {
                ..40 => (20_000, 0),
                40..80 => (0, 20_000),
                _ => (0, 0),
            };
            for (p, held) in [(a, ha), (b, hb)] {
                feed(
                    &mut m,
                    at,
                    MeterInput::Unsent {
                        peer: p,
                        bytes: Some(held),
                    },
                );
            }
            feed(&mut m, at, swarm_tick(Vec::new(), swarm(s, 200_000.0)));
            assert_eq!(read(&mut m, at), 200_000.0);
        }
    }

    #[test]
    fn one_peer_holding_its_echoes_makes_no_busy_span() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        for &p in &[a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
        }
        // a's echoes come 2 s late all along; b's at once.
        for i in 0..100 {
            let at = ms(i * 100);
            for &p in &[a, b] {
                write(&mut m, at, p, 4_000);
            }
            let links = vec![(a, link(at, 2_050, 2_050)), (b, link(at, 50, 50))];
            feed(&mut m, at, swarm_tick(links, swarm(s, 1e6)));
            assert!(m.parts().busy.is_none());
            assert_eq!(read(&mut m, at), 1e6);
        }
    }

    /// One link, at 100 kB/s to 4 s, then an uplink of 10 kB/s holding 2 s
    /// of the node's bytes.
    #[test]
    fn a_busy_period_sheds_what_an_uplink_stepped_down_from() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        let mut model = Model::new(&[a], 20_000, false, false);
        for i in 0..600 {
            let at = ms(i * 100);
            if i == 40 {
                model.links[0].share = 1_000;
                for _ in 0..20 {
                    model.write(&mut m, at, a, Class::Answer, 1_000);
                }
            }
            let frames = if i < 40 { 10 } else { 1 };
            for _ in 0..frames {
                model.write(&mut m, at, a, Class::Answer, 1_000);
            }
            model.tick(&mut m, at, Vec::new(), Vec::new(), Vec::new());
            let r = read(&mut m, at);
            match i {
                39 => assert!(r > 90_000.0, "{r}"),
                // From 4 s, what was queued then gone by 6.1 s, the uplink
                // carried no more than what went in: 10 kB/s over T s of a
                // period, in T - 2.1 s. Bounds reaching back past the step
                // stand below that.
                249 => assert!(r <= 10_000.0 * 21.0 / 18.9, "{r}"),
                // Then the uplink, but for what a 2 s queue hides of a 16 s
                // span: its bytes queued at the start go uncounted.
                599 => assert!(r <= 10_000.0 && r > 10_000.0 * 16.0 / 18.1, "{r}"),
                _ => {}
            }
        }
        assert!(m.parts().busy.is_some());
    }

    /// One link on an uplink of 10 kB/s, written as fast as it carries
    /// them, then from 20 s holding 2 s of the node's bytes.
    #[test]
    fn a_busy_span_leaves_what_the_uplink_showed_below_its_bound() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        let mut model = Model::new(&[a], 1_000, false, false);
        for i in 0..600 {
            let at = ms(i * 100);
            let frames = if i == 200 { 21 } else { 1 };
            for _ in 0..frames {
                model.write(&mut m, at, a, Class::Answer, 1_000);
            }
            model.tick(&mut m, at, Vec::new(), Vec::new(), Vec::new());
            let r = read(&mut m, at);
            if i == 199 {
                assert!(r > 9_900.0 && r <= 10_000.0, "{r}");
            }
        }
        // Busy, its capacity short of the uplink by what the queue hides of
        // a span, 16 s of 18; what the uplink showed before stands.
        let busy = m.parts().busy.unwrap();
        assert!(busy < 10_000.0 * 16.0 / 18.0, "{busy}");
        let r = read(&mut m, ms(59_900));
        assert!(r > 9_900.0 && r <= 10_000.0, "{r}");
    }

    /// One link on an uplink of 10 kB/s, in frames of 250 B: written 5 kB/s
    /// to 5 s, then holding 2 s of the node's bytes to 25 s, then written
    /// 7.5 kB/s in bursts just before each probe, which each wait 50 ms
    /// behind one, the queue empty for the 150 ms after. The readings at
    /// 24.9 s and at 94.9 s.
    fn busy_then_idling() -> (f64, f64) {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        let mut model = Model::new(&[a], 1_000, false, false);
        let mut before = 0.0;
        for i in 0..950 {
            let at = ms(i * 100);
            let frames = match i {
                0..50 => 2,
                50 => 84,
                51..250 => 4,
                _ if i % 2 == 0 => 6,
                _ => 0,
            };
            for _ in 0..frames {
                model.write(&mut m, at, a, Class::Answer, 250);
            }
            model.tick(&mut m, at, Vec::new(), Vec::new(), Vec::new());
            if i == 249 {
                before = read(&mut m, at);
            }
        }
        assert!(m.parts().busy.is_some());
        (before, read(&mut m, ms(94_900)))
    }

    #[test]
    fn a_queue_that_empties_between_probes_bounds_nothing() {
        // Busy all along: the queue held a frame for every probe. But it
        // emptied between them, so the uplink carried less than it could
        // then, and neither those spans nor a busy period across them
        // bound it from above: what it showed before stands.
        let (before, after) = busy_then_idling();
        assert!(before > 8_500.0 && before <= 10_000.0, "{before}");
        assert!(after >= before && after <= 10_000.0, "{before} {after}");
    }

    #[test]
    fn a_probe_held_in_its_transport_counts_what_passed_on_ahead_of_it() {
        // One read link, written as fast as its 10 kB/s uplink carries,
        // behind 40 kB from the start: each probe waits 4 s in the
        // transport. What passed on before a probe's send is what the
        // uplink carried over its span, less the 4 s: 16 s of 20 at most.
        // What passed on until the probe did, all ahead of it, is nearly
        // all it carried by the echo.
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        let mut model = Model::new(&[a], 1_000, true, false);
        for i in 0..400 {
            let at = ms(i * 100);
            let frames = if i == 0 { 41 } else { 1 };
            for _ in 0..frames {
                model.write(&mut m, at, a, Class::Answer, 1_000);
            }
            model.tick(&mut m, at, Vec::new(), Vec::new(), Vec::new());
        }
        let r = read(&mut m, ms(39_900));
        assert!(r > 9_500.0 && r <= 10_000.0, "{r}");
    }

    #[test]
    fn a_link_read_before_the_others_shows_nothing_passed_on_ahead_of_it() {
        // Link b's transport passes all it is written, 20 kB/s, to an
        // uplink of 10 kB/s below; a's held 1 kB when read at 2 s, and isn't
        // read again. a's probe, sent at 2.1 s behind that 1 kB, comes back
        // at 5 s. a's last reading still holds the 1 kB, but b's bytes
        // passed on since went in after a's probe for all it shows, and
        // still queue: only what b had passed on by 2 s went ahead of it.
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut m = Meter::new();
        for p in [a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
        }
        for i in 0..60 {
            let at = ms(i * 100);
            write(&mut m, at, b, 2_000);
            feed(
                &mut m,
                at,
                MeterInput::Unsent {
                    peer: b,
                    bytes: Some(0),
                },
            );
            if i == 20 {
                write(&mut m, at, a, 1_000);
                feed(
                    &mut m,
                    at,
                    MeterInput::Unsent {
                        peer: a,
                        bytes: Some(1_000),
                    },
                );
            }
            let echo = (i >= 50).then(|| PathReading {
                samples: 2,
                at: ms(5_000),
                rtt: d(2_900),
                base: Some(d(50)),
                recent_min: Some(d(2_900)),
                in_flight: 0,
                rate: None,
                queued: None,
                written_since: 0,
            });
            feed(&mut m, at, links_tick(vec![(a, echo), (b, None)]));
        }
        let r = read(&mut m, ms(5_900));
        assert!(r <= 10_000.0, "{r}");
    }

    /// One link echoes once, then never, and is written 1 MiB a tick, 4 GiB
    /// in all; another is written 10 kB a tick and echoes every tick at
    /// once: an uplink carrying 100 kB/s, as the second shows.
    #[test]
    fn a_stale_echo_counts_nothing_however_much_is_written_since() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut m = Meter::new();
        for p in [a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
        }
        let a_echo = echo(ms(0), 50, 0);
        feed(
            &mut m,
            ms(0),
            links_tick(vec![(a, a_echo), (b, echo(ms(0), 50, 0))]),
        );
        for i in 1..4_200 {
            let at = ms(i * 100);
            write(&mut m, at, a, 1 << 20);
            write(&mut m, at, b, 10_000);
            feed(
                &mut m,
                at,
                links_tick(vec![(a, a_echo), (b, echo(at, 50, 10_000))]),
            );
            let r = read(&mut m, at);
            assert!(r <= 100_000.0, "{i} {r}");
            // What a has written and no echo has shown gone stays unshown,
            // past 2 GiB and 4 GiB as before.
            if i > 30 {
                assert!(m.find(a).unwrap().queued, "{i}");
            }
        }
    }

    #[test]
    fn what_passed_on_ahead_of_a_probe_counts_past_4_gib() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        // One read link that passed on 5 GiB at first, then 1 MiB a tick.
        for i in 0..300 {
            let at = ms(i * 100);
            write(&mut m, at, a, if i == 0 { 5 << 30 } else { 1 << 20 });
            feed(
                &mut m,
                at,
                MeterInput::Unsent {
                    peer: a,
                    bytes: Some(0),
                },
            );
            feed(&mut m, at, links_tick(vec![(a, None)]));
        }
        // A probe behind 100.5 MiB more went in after the tick that had
        // passed on 100, the latest that still held some of those.
        let slot = m.peers.iter().position(|p| p.key == Some(a)).unwrap();
        let mib = 1 << 20;
        assert_eq!(
            m.passed_ahead(slot, (5 << 30) + 100 * mib + mib / 2),
            Some((5 << 30) + 100 * mib)
        );
    }

    #[test]
    fn spans_end_at_the_latest_probe_sent_of_the_links_echoed_lately() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b, c) = (peers.insert(()), peers.insert(()), peers.insert(()));
        let at = ms(10_000);
        let newest = |links| {
            let MeterInput::Tick(tick) = links_tick(links) else {
                unreachable!()
            };
            delays(at, &tick).0
        };
        // a's probe went 600 ms before its echo, b's 100 ms, 200 ms ago.
        let (ra, rb) = (echo(at, 600, 0), echo(at - d(200), 100, 0));
        assert_eq!(newest(vec![(a, ra), (b, rb)]), Some(at - d(300)));
        // c was echoed more than a second ago: it ends no span.
        assert_eq!(newest(vec![(c, echo(at - d(1_100), 10, 0))]), None);
    }

    #[test]
    fn a_bound_over_no_time_is_none() {
        // A span's end can move back, behind its start and what was queued
        // there: no time, so no bound.
        let mut m = Meter::new();
        for i in 0..20 {
            feed(&mut m, ms(i * 100), links_tick(Vec::new()));
        }
        assert!(m.upper_over(ms(1_000), ms(1_500), d(500)).is_none());
        assert!(m.upper_over(ms(1_000), ms(1_400), d(500)).is_none());
        assert!(m.upper_over(ms(1_000), ms(1_600), d(500)).is_some());
    }

    #[test]
    fn a_childs_span_under_its_clock_step_counts_nothing() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let kids = [peers.insert(()), peers.insert(())];
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        for &k in &kids {
            add(&mut m, ms(0), k, MeterLinkKind::DataChannel);
            for _ in 0..3 {
                push(&mut m, ms(0), k, s, 7, 4_000);
            }
        }
        // Both read 8000 B past the first frame within half a millisecond.
        let span = Duration::from_micros(500);
        feed(
            &mut m,
            ms(100),
            tick(
                kids.iter()
                    .map(|&k| report(k, s, ms(100), 7, 12_000, span))
                    .collect(),
            ),
        );
        assert_eq!(read(&mut m, ms(100)), 1.0);
    }

    #[test]
    fn a_silent_childs_figure_ages_out() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let kids = [peers.insert(()), peers.insert(())];
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        for &k in &kids {
            add(&mut m, ms(0), k, MeterLinkKind::DataChannel);
            for _ in 0..3 {
                push(&mut m, ms(0), k, s, 7, 4_000);
            }
        }
        // Both read 8000 B past the first frame in 10 ms, then say nothing
        // more, and stay; their links' echoes show all gone.
        let links = |at: Time| kids.iter().map(|&k| (k, echo(at, 50, 0))).collect();
        let reports = kids
            .iter()
            .map(|&k| report(k, s, ms(100), 7, 12_000, d(10)))
            .collect();
        feed(
            &mut m,
            ms(100),
            full_tick(links(ms(100)), reports, Vec::new(), Vec::new()),
        );
        for sec in 1..=700 {
            feed(&mut m, ms(sec * 1_000), links_tick(links(ms(sec * 1_000))));
            let r = read(&mut m, ms(sec * 1_000));
            match sec {
                // It stands half the evidence lifetime at least.
                ..290 => assert_eq!(r, 800_000.0, "{sec}"),
                // And goes within the lifetime.
                601.. => assert_eq!(r, 1.0, "{sec}"),
                _ => {}
            }
        }
    }

    #[test]
    fn a_queue_ends_where_its_last_waited_probe_shows_it_held() {
        // Probes sent 150 ms apart, each echoed 300 ms on, every one waiting
        // 200 ms or more: the queue never emptied from the tick of the first
        // until 200 ms after the last.
        let mut m = Meter::new();
        for i in 0..=20 {
            feed(&mut m, ms(i * 100), links_tick(Vec::new()));
        }
        for t in [1_000, 1_150, 1_300] {
            put(&mut m.waits, &mut m.next_wait, (ms(t), d(300)));
        }
        let at = ms(2_000);
        assert_eq!(m.drained(at, ms(1_400), d(200)), Some((ms(1_000), d(300))));
        // To 1.6 s it may have emptied after the last.
        assert_eq!(m.drained(at, ms(1_600), d(200)), None);
    }

    #[test]
    fn a_busy_span_ends_with_the_echoes_that_show_it() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut m = Meter::new();
        // A 20 kB/s uplink whose queue holds 300 ms of the node's bytes
        // from 1 s on; at 10 s the echoes stop.
        let mut model = Model::new(&[a, b], 1_000, false, false);
        for &p in &[a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
        }
        for i in 0..100 {
            let at = ms(i * 100);
            for &p in &[a, b] {
                if i == 10 {
                    model.write(&mut m, at, p, Class::Answer, 3_000);
                }
                model.write(&mut m, at, p, Class::Answer, 1_000);
            }
            model.tick(&mut m, at, Vec::new(), Vec::new(), Vec::new());
        }
        assert!(m.parts().busy.is_some());
        // A probe echoed more than a second ago ends no busy span.
        for i in 100..120 {
            let at = ms(i * 100);
            feed(&mut m, at, links_tick(model.last.clone()));
            if i >= 110 {
                assert!(m.parts().busy.is_none(), "{i}");
            }
        }
    }

    #[test]
    fn a_busy_span_marks_only_the_links_echoed_lately() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        for &p in &[a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
        }
        // a, on a 10 kB/s uplink under a prior of 50 kB/s, holds 300 ms of
        // the node's bytes from 4 s; b echoed once, at the start.
        let mut model = Model::new(&[a], 1_000, false, false);
        model.extra = vec![(b, echo(ms(0), 50, 0))];
        for i in 0..100 {
            let at = ms(i * 100);
            if i == 40 {
                model.write(&mut m, at, a, Class::Answer, 3_000);
            }
            model.write(&mut m, at, a, Class::Answer, 1_000);
            model.tick(&mut m, at, Vec::new(), vec![swarm(s, 50_000.0)], Vec::new());
        }
        assert!(m.parts().busy.is_some());
        assert!(read(&mut m, ms(9_900)) <= 10_000.0);
        // With a gone, nothing shows the uplink full.
        feed(
            &mut m,
            ms(10_000),
            MeterInput::PeerRemoved {
                peer: a,
                clock: ms(10_000),
            },
        );
        model.links.clear();
        model.tick(
            &mut m,
            ms(10_000),
            Vec::new(),
            vec![swarm(s, 50_000.0)],
            Vec::new(),
        );
        assert_eq!(read(&mut m, ms(10_000)), 50_000.0);
    }

    #[test]
    fn control_frames_alone_make_no_busy_span() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        // A 20 kB/s uplink under a prior of 50 kB/s, its queue holding 300
        // ms of the node's control frames, 4 kB each, from 1 s on.
        let mut model = Model::new(&[a, b], 1_000, false, false);
        for &p in &[a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
        }
        for i in 0..100 {
            let at = ms(i * 100);
            for &p in &[a, b] {
                if i == 10 {
                    model.write(&mut m, at, p, Class::Control, 4_000);
                }
                if i % 4 == 0 {
                    model.write(&mut m, at, p, Class::Control, 4_000);
                }
            }
            model.tick(&mut m, at, Vec::new(), vec![swarm(s, 50_000.0)], Vec::new());
        }
        assert!(m.parts().busy.is_none());
        assert_eq!(read(&mut m, ms(9_900)), 50_000.0);
    }

    #[test]
    fn a_peer_gone_with_bytes_unsent_adds_none_to_what_went_in() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        feed(&mut m, ms(0), links_tick(vec![(a, None)]));
        write(&mut m, ms(50), a, 100_000);
        feed(
            &mut m,
            ms(50),
            MeterInput::Unsent {
                peer: a,
                bytes: Some(100_000),
            },
        );
        feed(&mut m, ms(100), links_tick(vec![(a, None)]));
        feed(
            &mut m,
            ms(150),
            MeterInput::PeerRemoved {
                peer: a,
                clock: ms(150),
            },
        );
        feed(&mut m, ms(200), links_tick(Vec::new()));
        assert_eq!(m.ledger_at(ms(200)).map(|e| e.1), Some(0));
    }

    #[test]
    fn unread_links_filled_past_the_uplink_read_no_more_than_it() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        // 25 kB/s written into a 10 kB/s uplink, the transport taking all.
        let mut model = Model::new(&[a], 1_000, false, false);
        for i in 0..200 {
            let at = ms(i * 100);
            model.write(&mut m, at, a, Class::Answer, 2_500);
            model.tick(&mut m, at, Vec::new(), Vec::new(), Vec::new());
            let r = read(&mut m, at);
            assert!(r <= 10_000.0, "{i}: {r}");
        }
        assert!(m.parts().busy.is_some());
        let r = read(&mut m, ms(19_900));
        assert!(r > 9_000.0, "{r}");
    }

    #[test]
    fn a_burst_gone_within_a_second_reads_as_a_second() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut m = Meter::new();
        for &p in &[a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
        }
        for i in 0..20 {
            let at = ms(i * 100);
            feed(
                &mut m,
                at,
                links_tick(vec![(a, echo(at, 50, 0)), (b, echo(at, 50, 0))]),
            );
        }
        // b's probe at 2.1 s waits behind 5 kB written at 2 s, gone by
        // 2.15 s; a's probes say nothing was written to it.
        write(&mut m, ms(2_000), b, 5_000);
        for i in 20..30 {
            let at = ms(i * 100);
            let eb = if i < 22 {
                echo(ms(1_900), 50, 5_000)
            } else {
                echo(ms(2_200), 100, 0)
            };
            feed(&mut m, at, links_tick(vec![(a, echo(at, 50, 0)), (b, eb)]));
        }
        let r = read(&mut m, ms(2_900));
        assert!(r <= 5_000.0, "{r}");
    }

    #[test]
    fn a_stale_echo_moves_nothing() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        for i in 0..20 {
            let at = ms(i * 100);
            write(&mut m, at, a, 10_000);
            feed(&mut m, at, links_tick(vec![(a, echo(at, 50, 10_000))]));
        }
        let fresh = m.parts().sent_peak;
        // An echo, newly come, of a probe sent before the latest echoed.
        feed(
            &mut m,
            ms(2_000),
            links_tick(vec![(a, echo(ms(2_000), 1_000, 100_000))]),
        );
        assert_eq!(m.parts().sent_peak, fresh);
    }

    #[test]
    fn runner_share_counts_however_small() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        // The runner's frames are 4 in 10 of the link's bytes.
        for i in 0..40 {
            let at = ms(i * 100);
            feed(
                &mut m,
                at,
                MeterInput::Taken {
                    peer: a,
                    class: Class::Answer,
                    bytes: 4_000,
                    swarm: None,
                    unit: None,
                },
            );
            feed(
                &mut m,
                at,
                MeterInput::LinkWritten {
                    peer: a,
                    bytes: 10_000,
                },
            );
            feed(&mut m, at, links_tick(vec![(a, echo(at, 50, 10_000))]));
        }
        let r = read(&mut m, ms(3_900));
        assert!(r > 38_000.0 && r <= 40_000.0, "{r}");
    }

    #[test]
    fn runner_share_counts_no_more_than_the_links() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        // The runner wrote twice what the transport has taken.
        for i in 0..40 {
            let at = ms(i * 100);
            feed(
                &mut m,
                at,
                MeterInput::Taken {
                    peer: a,
                    class: Class::Answer,
                    bytes: 20_000,
                    swarm: None,
                    unit: None,
                },
            );
            feed(
                &mut m,
                at,
                MeterInput::LinkWritten {
                    peer: a,
                    bytes: 10_000,
                },
            );
            feed(&mut m, at, links_tick(vec![(a, echo(at, 50, 10_000))]));
        }
        let r = read(&mut m, ms(3_900));
        assert!(r > 95_000.0 && r <= 100_000.0, "{r}");
    }

    #[test]
    fn the_prior_is_of_all_chunks_once_past_the_latest_two_seconds() {
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let at = |elapsed| {
            let mut m = Meter::new();
            let f = SwarmFacts {
                streams: 2,
                stream_rate: 1_000.0,
                early_rate: Some(3_000.0),
                elapsed: d(elapsed),
                ..swarm(s, 0.0)
            };
            feed(&mut m, ms(0), swarm_tick(Vec::new(), f));
            read(&mut m, ms(0))
        };
        assert_eq!(at(1_500), 2_000.0);
        assert_eq!(at(5_000), 6_000.0);
    }

    #[test]
    fn evidence_stands_for_its_lifetime_then_goes() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        for i in 0..40 {
            let at = ms(i * 100);
            write(&mut m, at, a, 10_000);
            feed(&mut m, at, links_tick(vec![(a, echo(at, 50, 10_000))]));
        }
        let shown = read(&mut m, ms(3_900));
        for i in 40..6_100 {
            let at = ms(i * 100);
            feed(&mut m, at, links_tick(Vec::new()));
            let r = read(&mut m, at);
            if i < 6_000 {
                assert_eq!(r, shown, "{i}");
            } else if i >= 6_005 {
                assert_eq!(r, 1.0, "{i}");
            }
        }
    }

    #[test]
    fn inputs_for_peers_not_added_take_no_slot() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let mut m = Meter::new();
        for _ in 0..2 * MAX_PEERS {
            let k = peers.insert(());
            feed(
                &mut m,
                ms(0),
                MeterInput::Unsent {
                    peer: k,
                    bytes: Some(5),
                },
            );
            feed(&mut m, ms(0), MeterInput::LinkWritten { peer: k, bytes: 5 });
            feed(
                &mut m,
                ms(0),
                MeterInput::Link {
                    peer: k,
                    kind: MeterLinkKind::DataChannel,
                },
            );
        }
        assert!(m.peers.iter().all(|p| p.key.is_none()));
        let a = peers.insert(());
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        for i in 0..40 {
            let at = ms(i * 100);
            write(&mut m, at, a, 10_000);
            feed(&mut m, at, links_tick(vec![(a, echo(at, 50, 10_000))]));
        }
        assert!(read(&mut m, ms(3_900)) > 90_000.0);
    }

    #[test]
    fn builds_and_ticks_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let mut m = Meter::new();
                feed(&mut m, ms(0), links_tick(Vec::new()));
                m.reading(ms(0))
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn memory_is_under_a_mib_and_the_meter_is_send() {
        fn send<T: Send>() {}
        send::<Meter>();
        let bytes = std::mem::size_of::<Meter>()
            + std::mem::size_of::<[Peer; MAX_PEERS]>()
            + 2 * std::mem::size_of::<[(Time, u64); LEDGER]>()
            + std::mem::size_of::<[(Time, usize, u64); MAX_PEERS * ECHOES]>()
            + std::mem::size_of::<[(PeerKey, usize); MAX_PEERS]>();
        assert!(bytes < 1 << 20, "{bytes}");
        eprintln!("upmeter: {} KiB", bytes / 1024);
    }

    #[test]
    fn a_busy_span_alone_ends_the_prior() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let (a, b) = (peers.insert(()), peers.insert(()));
        let mut swarms = slotmap::SlotMap::<SwarmKey, ()>::with_key();
        let s = swarms.insert(());
        let mut m = Meter::new();
        // A 20 kB/s uplink, under a prior of 50 kB/s, the frames 4 kB.
        // From 1 s its queue holds 3 kB of each link: less than a frame
        // each, 6 kB of both more.
        let mut model = Model::new(&[a, b], 1_000, false, false);
        for &p in &[a, b] {
            feed(&mut m, ms(0), MeterInput::PeerAdded(p));
            model.write(&mut m, ms(0), p, Class::Answer, 4_000);
        }
        for i in 0..100 {
            let at = ms(i * 100);
            for &p in &[a, b] {
                if i == 10 {
                    model.write(&mut m, at, p, Class::Answer, 3_000);
                }
                if i >= 10 {
                    model.write(&mut m, at, p, Class::Answer, 1_000);
                }
            }
            model.tick(&mut m, at, Vec::new(), vec![swarm(s, 50_000.0)], Vec::new());
            if i == 9 {
                assert_eq!(read(&mut m, at), 50_000.0);
            }
        }
        let r = read(&mut m, ms(9_900));
        assert!(r <= 20_000.0, "{r}");
        assert!(m.parts().busy.is_some());
    }

    #[test]
    fn a_busy_span_bound_drops_spans_that_reach_back_past_a_step() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        // 100 kB/s to 4 s; then the uplink steps down to 10 kB/s, its
        // queue holding 200 ms: a busy span with a bound from above.
        let mut model = Model::new(&[a], 20_000, false, false);
        for i in 0..100 {
            let at = ms(i * 100);
            if i == 40 {
                model.links[0].share = 1_000;
                for _ in 0..2 {
                    model.write(&mut m, at, a, Class::Answer, 1_000);
                }
            }
            let frames = if i < 40 { 10 } else { 1 };
            for _ in 0..frames {
                model.write(&mut m, at, a, Class::Answer, 1_000);
            }
            model.tick(&mut m, at, Vec::new(), Vec::new(), Vec::new());
        }
        assert!(m.parts().busy.is_some());
        let r = read(&mut m, ms(9_900));
        assert!(r <= 10_000.0 && r > 8_000.0, "{r}");
    }

    #[test]
    fn a_read_transport_passing_all_reads_no_more_than_the_uplink_below() {
        let mut peers = slotmap::SlotMap::<PeerKey, ()>::with_key();
        let a = peers.insert(());
        let mut m = Meter::new();
        feed(&mut m, ms(0), MeterInput::PeerAdded(a));
        // 25 kB/s written; the transport, read, passes all at once to a
        // queue below it that the 10 kB/s uplink drains.
        let mut model = Model::new(&[a], 1_000, true, false);
        model.links[0].passes = true;
        for i in 0..200 {
            let at = ms(i * 100);
            model.write(&mut m, at, a, Class::Answer, 2_500);
            model.tick(&mut m, at, Vec::new(), Vec::new(), Vec::new());
            let r = read(&mut m, at);
            assert!(r <= 10_000.0, "{i}: {r}");
        }
    }
}
