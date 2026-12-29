// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The socket provider: turmoil's sockets, with TCP send buffers in WAN
//! mode when [`Scenario::send_buffer`](crate::Scenario::send_buffer) is set.
//!
//! turmoil accepts every write at once, so in WAN mode a sender's writes
//! queue on its access link however far behind it falls, and nothing
//! pushes back on vnic. With send buffers a TCP connection whose socket has
//! a `TCP_NOTSENT_LOWAT` mark (the node's
//! [`TcpSocketConfig`](strims_node::TcpSocketConfig)) holds its writes while
//! its unsent bytes reach the mark, as Linux does: Linux checks the mark
//! only as a write starts a new buffer, and fills that buffer to a GSO
//! segment ([`GSO_SEGMENT`]) first, so a burst of writes leaves up to the
//! mark plus a segment unsent, not the mark alone. A write it refuses
//! leaves the socket unwritable until its unsent bytes fall under half the
//! mark, as a real socket's readiness does, however often its writer is
//! polled meanwhile. With [`SendBuffer::window`] the bytes a write's
//! connection's window lets out at once count as sent from the write, as
//! Linux's write pushes what the window allows before the next
//! (`tcp_push`): a burst of writes leaves its first window's bytes out of
//! the mark and out of the buffer it fills, whose unsent remainder later
//! writes join, though the scheduler admits them only at its next walk
//! (sent at the step they were written in). Each write is stamped with
//! its order on the host, so the WAN scheduler hands a sender's segments
//! to its uplink in the order its sockets took them. A byte is
//! unsent from its write until the WAN scheduler admits its segment: to
//! the sender's uplink queue once that queue holds less than
//! [`SendBuffer::uplink_queue`] of transmission time, where the segment's
//! timing on the WAN doesn't change (only when the writer may write again
//! does); or, with [`SendBuffer::window`], when the connection's
//! congestion window lets it out, so a slow receiver or a long round trip
//! holds back that connection alone (see the WAN scheduler).
//!
//! A connection that carries a modelled data channel
//! ([`SimNet::open_channel_as`]) takes writes as a channel does instead: each
//! whole, as a message, while its buffered amount (bytes unsent, and for a
//! stack whose amount counts them, sent and not yet acknowledged by a SACK:
//! [`SctpProfile::buffered_flight`])
//! is under the channel's cap, and once that is reached, again only from
//! under half of it. A node's channel is
//! paced as the browser's `DcSocket` paces it: under its own pacer's cap,
//! and the host's channels together under a [`HostPacer`]'s, each waiting
//! for its mark once refused: one the host holds reads the host's load
//! again every [`HOST_POLL`] from its hold, as the browser's writer polls
//! it, against its hold's mark ([`HostHold`]), and goes once the load is
//! at it; nothing else wakes it. On a stack whose page counts a channel's amount itself
//! ([`SctpProfile::amount_at_sends`]), a node's writer and its host's
//! pacer read the amount so: each message written adds to it, and each of
//! the stack's answers takes off what the stack had sent of the channel by
//! the answer since its last ([`SendBuffers::answered`]: a send opportunity
//! of its association, on its host's thread, left the channel's queue
//! empty, or had sent more than 100 KiB of it since the last answer), the
//! messages written after left on; between, as the stack sends, it holds. A writer waiting for
//! its mark wakes on an answer, and its pacer reads the amount at its
//! check, as the browser's writer wakes on `bufferedamountlow` and reads
//! it at its loop's next turn; its pacers read the page's clock, whole
//! ms ([`page_time`]). A
//! write goes to turmoil as segments, which the window model's association
//! sends as packets: on sctp-proto, DATA chunks of the most a chunk
//! carries; on dcSCTP, the message whole, which the association cuts into
//! chunks as it sends ([`Chunking`]).
//!
//! # The host's polls
//!
//! A writer its host's pacer holds sleeps on a timer of its own, as the
//! browser's does (strims-wasm's `DcSocket::send`: `Sleep::until(now +
//! HOST_POLL)` from its hold, and again from each poll that finds the load
//! over its mark). A browser host's polls run as the browser's
//! ([`PacerTimers`]) by two switches:
//!
//! - with [`Scenario::pacer_lateness`](crate::Scenario::pacer_lateness),
//!   each timer fires as late as its kind's host pacer's do
//!   ([`crate::late`]), drawn once for each deadline: the writers held in
//!   one pass arm their timers against one reading of the page's clock
//!   (strims-wasm's `clock::now`, the turn's), for one deadline, and the
//!   event loop runs their callbacks in the order they were armed, as late
//!   as one another;
//! - with [`Scenario::pacer_turns`](crate::Scenario::pacer_turns), the
//!   writers whose polls come at one instant read the host's load in turn,
//!   in the order their polls were armed, each once the work of the one
//!   before it is done. A browser runs each timer's callback as a task of
//!   its own, and the writer it frees writes in its microtasks, the node
//!   task's hand-offs between included, until the host or its channel
//!   refuses it or it has nothing more to write, before the next callback
//!   reads the load: the first to go takes the host's room, and those after
//!   it are held for another poll. Under turmoil a host's tasks take turns
//!   within an instant, and every timer due at it fires at once, so a
//!   writer whose poll came waits ([`SendBuffers::turn`]) until it is the
//!   first of its host's due polls and none of its host's channels was
//!   checked or written over [`QUIET`] of its rounds through the host's
//!   runnable tasks, yielding to them between. It so waits for every check
//!   and write of its host's paced channels at the instant, not only the
//!   freed writer's chain: a write the node task hands another channel
//!   then goes first, as a microtask of the callback before it would,
//!   where a browser may run it in a task of its own after;
//! - with [`Scenario::pacer_hold_start`](crate::Scenario::pacer_hold_start),
//!   a pass's hold (the host's refusal of a write its node's pass handed
//!   a writer at the host's last frame write, [`HoldStarts`], the write's
//!   first try, by a writer no poll freed at that instant) begins whole ms
//!   past the frame write's due time, as [`crate::late`]'s hold start
//!   draws them, once for the pass, and no earlier than the pass: the
//!   page's work from the writer's timer to the write its host refuses
//!   takes about a ms, the writer beginning the write at its end and
//!   arming its poll's timer against the clock's reading then, and a
//!   writer that ran late meets its hold in its own ms. The writer waits
//!   for the start, its check's link log events (the write's begin
//!   among them, which the log otherwise has at the pass) going then, and
//!   arms its first poll from there. Its re-polls, and every other hold
//!   (after a release, after a poll's turn), arm at once;
//! - with [`Scenario::pacer_pass_start`](crate::Scenario::pacer_pass_start)
//!   too, every one of a pass's writes (those its node's pass handed a
//!   paced channel's writer at the host's last frame write, each its
//!   write's first try, by a writer no poll freed at that instant) begins
//!   at the pass's start, as [`crate::late`]'s pass start draws it, once
//!   for the pass, and no earlier than the pass: the page's work from the
//!   frame's write to its pass's hand-offs takes about a ms, its writers
//!   beginning their writes at its end, checking the loads then. Each
//!   such writer waits for the start before its check, logs its write's
//!   begin again there (the node's link writer logged it at the pass), and
//!   goes, waits or is held from there. A held one arms its first poll at
//!   the pass's start, but on a Chromium host without the timer probe,
//!   whose held writes draw hold starts of their own ([`crate::late`]'s
//!   `held_model`, drawn once for the pass): there it waits on for its own
//!   hold start if that is later, its check's log events and its write's
//!   begin going then, and arms its first poll from there. On the testbed
//!   a pass's hold comes after its writes to the children before it, 0.3
//!   to 0.6 ms past its first. The sim's node task takes no time, so the
//!   pass's hand-offs and its frame writer's pushes stay at the pass, the
//!   wait between in the link writer's.
//!
//! Off, and on a native host, a held writer polls every [`HOST_POLL`] on
//! time, and the writers whose polls come at one instant read the load as
//! their tasks run, their writes interleaving. With the host's timer log, a
//! browser host's writer hands it each poll as it reads the load, as the
//! browser's records its sleep's end: a timer of source `pacer`, armed at
//! the hold or the poll before, its deadline [`HOST_POLL`] past that
//! millisecond, its `repoll` false for the hold's first poll and true for
//! each after it.
//!
//! With the node's link log (`NodeConfig::link_log`, [`Net::log_link`]), a
//! connection hands it what the browser's writer would read: its buffered
//! amount (a TCP socket's unsent bytes) at each write it decides, with the
//! mark it then waits for, and what holds the write (its own cap, the
//! host's, or a socket's mark); and a paced channel's `bufferedamountlow`
//! as the browser fires it: each time its amount falls to its threshold
//! from above, its writer waiting or not. The threshold is the mark of the
//! writer's last refusal, and half the channel's cap before one, as the
//! browser sets it as it opens the channel.
//!
//! # The page's time within the step
//!
//! With [`Scenario::page_writes`](crate::Scenario::page_writes), a browser
//! host's page sends the messages of an instant one after another, as its
//! worker runs a pass's writes ([`PageClock`]): each begins past the
//! instant by the `send`s made at it before and the worker's work between,
//! its segments going to its uplink then, among the WAN scheduler's
//! events, and the link log's records at the instant read that clock. Its
//! checks still read the amount the page counted at the instant.

// `Net` sockets are `Send`, so the state they share with the scheduler
// sits behind a lock, which only this module names. Everything runs on
// turmoil's thread, so it is never contended.
#![allow(clippy::disallowed_types)]

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};

use strims_base::time::{Duration, Time};
use strims_node::config::{LinkSink, TimerSink};
use strims_node::event::{LinkEvent, SampleSource, TimerRecord, TimerSource, WriteWait};
use strims_node::{
    CaptureSample, ChannelPacer, HOST_POLL, HostCheck, HostHold, HostPacer, HostSum, LinkProbe,
    LinkSetup, Net, TcpOptions, TcpSocketConfig, TurmoilNet,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::fast_map::FastMap;
use crate::late::{Lateness, Source};
use crate::spec::SendBuffer;
use crate::wan::{Chunking, SctpProfile, SharedWan, sim_time};

/// A TCP connection by its local and peer addresses.
pub(crate) type ConnKey = (SocketAddr, SocketAddr);

#[derive(Debug, Default)]
struct Conn {
    /// The socket's `TCP_NOTSENT_LOWAT`, once the node set it.
    lowat: Option<u64>,
    /// Bytes written and not yet admitted to the uplink queue ...
    unsent: u64,
    /// ... and of them, those in the last buffer a write started, which
    /// later writes fill to [`GSO_SEGMENT`] whatever the mark.
    tail: u64,
    /// What the connection's window lets out of its next writes at once,
    /// in packets, as the WAN scheduler last found it
    /// ([`SendBuffers::set_rooms`]) ...
    room: u64,
    /// ... and of `unsent`, the bytes written into it: sent from their
    /// write as far as the mark and the tail go, the scheduler admitting
    /// them at its next walk.
    early: u64,
    /// The writer a refused write left waiting. Until it is woken the
    /// socket stays unwritable, as a real socket's readiness does once a
    /// write would block: it isn't polled again before the wake.
    waker: Option<Waker>,
    /// The host-wide order of each write (one turmoil segment) the WAN
    /// scheduler hasn't taken yet, whether it ends a data channel's
    /// message, whether the page counted it in its amount
    /// ([`Conn::shown`]), and when a browser's page began its message's
    /// `send` ([`PageClock`]; `None`: at the step's instant). Bound: the
    /// connection's segments written in one step.
    writes: VecDeque<(u64, bool, bool, Option<Time>)>,
    /// A data channel's cap and how it cuts its writes into records, and
    /// its bytes sent and not yet acknowledged.
    channel: Option<(u64, Chunking)>,
    unacked: u64,
    /// The channel's buffered amount counts `unacked`.
    flight: bool,
    /// A node's channel: its writer paces the buffered amount
    /// ([`ChannelPacer`]) under the cap, and while it waits, reads the
    /// amount only once it falls to the mark it waits for.
    pacer: Option<ChannelPacer>,
    low: u64,
    /// The pacer refused the last write: the channel waits on its own cap.
    waits: bool,
    /// The writer's hold by the host's pacer, until its write goes.
    hold: HostHold,
    /// The channel's `bufferedAmountLowThreshold`: the mark its writer set
    /// at its last refusal, half the channel's cap before one; and whether
    /// its amount was above it at its last reading, so that a fall to it
    /// fires the event.
    threshold: u64,
    above: bool,
    /// On a stack whose page counts the amount itself
    /// ([`SctpProfile::amount_at_sends`]), a node's channel's amount as its
    /// writer reads it (see the module docs).
    shown: Option<u64>,
    /// A browser node's channel: its host's page clock ([`PageClock`]),
    /// and when its writer, freed by its stack's answer, begins its task
    /// ([`PageClock::take`]), until its check takes it.
    page: Option<PageClock>,
    resume: Option<Time>,
    /// The node's link log, and the link's name in it ([`Net::log_link`]).
    log: Option<(u64, LinkSink)>,
    /// While a check may begin a pass's hold (see the module docs), the
    /// events it hands the log, which go once the check is decided, at once
    /// or at the hold's start. Bound: a check's.
    deferred: Option<Vec<LinkEvent>>,
}

impl Conn {
    fn record_all(&mut self, events: impl IntoIterator<Item = LinkEvent>) {
        for e in events {
            self.record(e);
        }
    }

    fn record(&mut self, event: LinkEvent) {
        if let Some(d) = &mut self.deferred {
            d.push(event);
        } else if let Some((link, sink)) = &self.log {
            sink.record(*link, event);
        }
    }

    /// The bytes Linux would count unsent (`tcp_notsent_bytes`): those
    /// written and not yet admitted, less those the window let out at
    /// once.
    fn notsent(&self) -> u64 {
        self.unsent.saturating_sub(self.early)
    }

    /// A data channel's buffered amount.
    fn buffered(&self) -> u64 {
        self.unsent + if self.flight { self.unacked } else { 0 }
    }

    /// A data channel's buffered amount as its writer reads it.
    fn amount(&self) -> u64 {
        self.shown.unwrap_or_else(|| self.buffered())
    }
}

/// The most a socket's buffer takes before Linux checks
/// `TCP_NOTSENT_LOWAT` again: a GSO segment, 64 KiB less its headers in
/// whole 1448-byte segments. TCP sockets always segment in software, so
/// this holds with the device's TSO and GSO off, as on the testbed, whose
/// sockets leave at most 63712 bytes unsent at a 16 KiB mark.
pub(crate) const GSO_SEGMENT: u64 = 44 * 1448;

/// Every connection's unsent bytes, shared by the hosts' sockets and the
/// WAN scheduler.
#[derive(Clone, Debug)]
pub(crate) struct SendBuffers(Arc<Mutex<Buffers>>);

#[derive(Debug)]
struct Buffers {
    model: SendBuffer,
    /// The next write's order.
    stamp: u64,
    /// Bound: one per open TCP connection.
    conns: FastMap<ConnKey, Conn>,
    /// Each host's paced channels, by its address. Bound: one per host.
    hosts: FastMap<IpAddr, HostChannels>,
    /// The data channels whose sockets closed since the WAN scheduler last
    /// took them ([`SendBuffers::take_closed`]). Bound: the channels the
    /// hosts closed in a step.
    closed: Vec<ConnKey>,
}

/// A host's paced channels together.
#[derive(Debug, Default)]
struct HostChannels {
    pacer: HostPacer,
    /// Bound: the host's open paced channels.
    channels: Vec<ConnKey>,
    /// With [`PacerTimers::turns`], the next poll's place among the host's
    /// in the order they were armed ...
    polls: u64,
    /// ... the checks and writes of the host's channels so far, and the
    /// looks of its due writers ...
    moves: u64,
    looks: u64,
    /// ... the writers whose polls came and that wait for their turn
    /// ([`SendBuffers::turn`]), by their polls' places. Bound: the host's
    /// paced channels ...
    due: Vec<Due>,
    /// ... and those that left them without their turn, having stopped
    /// looking ([`SendBuffers::evicted`]).
    evicted: u64,
}

/// A writer whose poll came, waiting for its turn ([`SendBuffers::turn`]).
#[derive(Debug)]
struct Due {
    conn: ConnKey,
    /// Its poll's place among the host's, and the instant it came.
    poll: u64,
    at: Time,
    /// The host's moves at its last look, its looks since they last moved,
    /// and the host's looks at its last.
    seen: u64,
    quiet: u32,
    last: u64,
}

/// The rounds through its host's runnable tasks a writer whose poll came
/// waits with its host's channels still ([`SendBuffers::turn`]) before it
/// takes its turn: the writer freed before it hands its node task its
/// write's done in one, and the node task hands it its next write in the
/// next; the third lets the node task's pass yield once between. Any of
/// the host's paced channels' checks or writes at the instant starts the
/// count again, the freed writer's or not (see the module docs).
pub(crate) const QUIET: u32 = 3;

impl HostChannels {
    /// The channels now.
    fn sum(&self, conns: &FastMap<ConnKey, Conn>, now: Time) -> HostSum {
        let mut sum = HostSum::default();
        for c in self.channels.iter().filter_map(|k| conns.get(k)) {
            if let Some(p) = &c.pacer {
                sum.add(p, now, c.amount() as usize, c.waits);
            }
        }
        sum
    }
}

impl SendBuffers {
    pub fn new(model: SendBuffer) -> SendBuffers {
        SendBuffers(Arc::new(Mutex::new(Buffers {
            model,
            stamp: 0,
            conns: FastMap::default(),
            hosts: FastMap::default(),
            closed: Vec::new(),
        })))
    }

    fn with<R>(&self, f: impl FnOnce(&mut Buffers) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn model(&self) -> SendBuffer {
        self.with(|b| b.model)
    }

    /// `conn`'s socket closed: its unsent bytes go with it, and a data
    /// channel's association closes at the end of the WAN scheduler's next
    /// walk, once the walk has sent the step's writes (the scheduler's
    /// `sctp_close`).
    pub(crate) fn close(&self, conn: ConnKey) {
        self.with(|x| {
            let Some(c) = x.conns.swap_remove(&conn) else {
                return;
            };
            if c.channel.is_some() {
                x.closed.push(conn);
            }
            if c.pacer.is_some()
                && let Some(h) = x.hosts.get_mut(&conn.0.ip())
            {
                h.channels.retain(|k| *k != conn);
                h.due.retain(|d| d.conn != conn);
            }
        });
    }

    /// The data channels whose sockets closed since the last take, in the
    /// order they closed.
    pub(crate) fn take_closed(&self) -> Vec<ConnKey> {
        self.with(|x| std::mem::take(&mut x.closed))
    }

    /// `conn`'s unsent bytes and `TCP_NOTSENT_LOWAT`, while it is open.
    fn conn(&self, conn: ConnKey) -> Option<(u64, Option<u64>)> {
        self.with(|b| b.conns.get(&conn).map(|c| (c.notsent(), c.lowat)))
    }

    /// What `conn`'s socket says it holds: a TCP socket's unsent bytes or a
    /// data channel's buffered amount, while it is open.
    fn held(&self, conn: ConnKey) -> Option<u64> {
        self.with(|b| {
            b.conns.get(&conn).map(|c| match c.channel {
                Some(_) => c.amount(),
                None => c.notsent(),
            })
        })
    }

    /// The order of `conn`'s next write the scheduler hasn't taken (writes
    /// on every connection count in the order the hosts made them),
    /// whether it ends a data channel's message, and whether its page
    /// counted it in its amount: a message of its own, not the setup's
    /// flights ([`SctpProfile::amount_at_sends`]), and when its page began
    /// its message's `send`, if past the step's instant ([`PageClock`]).
    pub fn next_write(&self, conn: ConnKey) -> Option<(u64, bool, bool, Option<Time>)> {
        self.with(|b| b.conns.get_mut(&conn)?.writes.pop_front())
    }

    /// Each of `rooms`' connections lets out that many packets of its next
    /// writes at once (see the module docs); a data channel's takes none.
    pub fn set_rooms(&self, rooms: &[(ConnKey, u64)]) {
        self.with(|b| {
            for &(conn, room) in rooms {
                if let Some(c) = b.conns.get_mut(&conn)
                    && c.channel.is_none()
                {
                    c.room = room;
                }
            }
        });
    }

    /// `len` bytes of `conn` reached the uplink queue at `at`. Returns the
    /// writer to wake, if it waits: once its unsent bytes are under half the
    /// mark, when Linux reports a socket with the mark writable. A data
    /// channel's bytes stay buffered until they are acknowledged
    /// ([`SendBuffers::acked`]) where its stack's amount counts the flight,
    /// and leave its amount now where it doesn't; a page that counts the
    /// amount reads it fall only as its stack answers
    /// ([`SendBuffers::answered`]).
    pub fn admit(&self, conn: ConnKey, len: usize, at: Time) -> Option<Waker> {
        self.with(|b| {
            let c = b.conns.get_mut(&conn)?;
            let early = c.early.min(len as u64);
            c.early -= early;
            c.unsent = c.unsent.saturating_sub(len as u64);
            c.tail = c.tail.min(c.notsent());
            if c.channel.is_some() {
                c.unacked = c.unacked.saturating_add(len as u64);
                return if c.flight || c.shown.is_some() {
                    None
                } else {
                    release(b, conn, at)
                };
            }
            let lowat = c.lowat?;
            if 2 * c.notsent() < lowat {
                c.waker.take()
            } else {
                None
            }
        })
    }
}

impl SendBuffers {
    /// A socket's connection `conn` carrying a data channel of `profile`'s.
    #[cfg(test)]
    pub(crate) fn open_test_channel(&self, conn: ConnKey, profile: &SctpProfile) {
        self.with(|x| x.conns.insert(conn, Conn::default()));
        self.open_channel(conn, 1 << 20, profile);
    }

    /// `conn` carries a data channel of `cap` bytes buffered at most, sent
    /// as `profile` sends (its chunks, and whether its buffered amount
    /// counts the flight).
    fn open_channel(&self, conn: ConnKey, cap: u64, profile: &SctpProfile) {
        self.with(|b| {
            if let Some(c) = b.conns.get_mut(&conn) {
                c.channel = Some((cap, Chunking::new(profile)));
                // The browser's `DcSocket::new`: half the channel's cap.
                c.threshold = cap / 2;
                c.flight = profile.buffered_flight;
            }
        });
    }

    /// Data channel `conn`'s writer paces it from now on, as a node's page
    /// paces its link's messages, among its host's paced channels, and on a
    /// stack whose page counts the amount (`profile`'s), counts it from
    /// none.
    fn pace(&self, conn: ConnKey, profile: &SctpProfile) {
        self.with(|b| {
            if let Some(c) = b.conns.get_mut(&conn)
                && c.channel.is_some()
                && c.pacer.is_none()
            {
                c.pacer = Some(ChannelPacer::default());
                c.shown = profile.amount_at_sends.then_some(0);
                b.hosts.entry(conn.0.ip()).or_default().channels.push(conn);
            }
        });
    }

    /// A SACK acknowledged `len` bytes of data channel `conn` at `at`.
    /// Returns the writer to wake once its buffered amount is under half
    /// its cap, or a paced writer's waiting on its own cap once it is at
    /// its mark.
    pub fn acked(&self, conn: ConnKey, len: usize, at: Time) -> Option<Waker> {
        self.with(|b| {
            let c = b.conns.get_mut(&conn)?;
            c.unacked = c.unacked.saturating_sub(len as u64);
            if c.flight { release(b, conn, at) } else { None }
        })
    }

    /// Data channel `conn`'s stack answered its page at `at` that it sent
    /// `sent` bytes since its last answer: a page that counts the amount
    /// ([`SctpProfile::amount_at_sends`]) takes them off its count. Returns
    /// the writer to wake, a paced writer's waiting on its own cap once the
    /// amount is at its mark.
    ///
    /// With its page taking answers within the step
    /// ([`Scenario::page_answers`](crate::Scenario::page_answers)), the page
    /// takes it once its worker is free ([`PageClock::take`]), its
    /// `bufferedamountlow` then, and the writer it frees begins its task
    /// past that ([`PAGE_ANSWER_BUSY`], [`PAGE_ANSWER_IDLE`]).
    pub fn answered(&self, conn: ConnKey, sent: usize, at: Time) -> Option<Waker> {
        self.with(|b| {
            let c = b.conns.get_mut(&conn)?;
            let take = c
                .page
                .as_ref()
                .filter(|p| c.shown.is_some() && p.answers())
                .map(|p| p.take(at));
            if let Some(s) = &mut c.shown {
                debug_assert!(
                    sent as u64 <= *s,
                    "{conn:?}: an answer of {sent} bytes against a count of {s}"
                );
                *s = s.saturating_sub(sent as u64);
            }
            let woke = release(b, conn, take.map_or(at, |(t, _)| t));
            if woke.is_some()
                && let Some((t, busy)) = take
                && let Some(c) = b.conns.get_mut(&conn)
            {
                let from = t + if busy {
                    PAGE_ANSWER_BUSY
                } else {
                    PAGE_ANSWER_IDLE
                };
                c.resume = Some(from);
                if let Some(p) = &c.page {
                    p.freed(from);
                }
            }
            woke
        })
    }

    /// Data channel `conn`'s page runs by `page`, its host's clock.
    fn set_page(&self, conn: ConnKey, page: Option<PageClock>) {
        self.with(|b| {
            if let Some(c) = b.conns.get_mut(&conn) {
                c.page = page;
            }
        });
    }

    /// Data channel `conn`'s buffered amount, as its writer reads it.
    pub fn buffered(&self, conn: ConnKey) -> Option<u64> {
        self.with(|b| {
            let c = b.conns.get(&conn)?;
            c.channel.map(|_| c.amount())
        })
    }

    /// The place among its host's of the poll `conn`'s writer arms now.
    fn arm_poll(&self, conn: &ConnKey) -> u64 {
        self.with(|x| {
            let h = x.hosts.entry(conn.0.ip()).or_default();
            let poll = h.polls;
            h.polls += 1;
            poll
        })
    }

    /// Whether `conn`'s writer, whose poll `poll` came, takes its turn at
    /// `now` to read its host's load (see the module docs): once it is the
    /// first of its host's due polls and the host's channels were neither
    /// checked nor written over its last [`QUIET`] looks, whichever of
    /// the host's channels moved. Its first look puts it among the due;
    /// one that takes its turn leaves them. A writer that doesn't yields to
    /// the host's other tasks and looks again, so every due writer looks
    /// once a round: one that stopped looking (its task gone) leaves them
    /// once the others looked [`QUIET`] and two rounds past its last, and
    /// none waits past its instant, each counted
    /// ([`SendBuffers::evicted`]).
    fn turn(&self, conn: &ConnKey, poll: u64, now: Time) -> bool {
        self.with(|x| {
            let Some(h) = x.hosts.get_mut(&conn.0.ip()) else {
                return true;
            };
            h.looks += 1;
            let (looks, moves) = (h.looks, h.moves);
            let rounds = u64::from(QUIET + 2) * h.due.len() as u64;
            let before = h.due.len();
            h.due
                .retain(|d| d.conn == *conn || (d.at == now && looks - d.last <= rounds));
            h.evicted += (before - h.due.len()) as u64;
            let Some(i) = h.due.iter().position(|d| d.conn == *conn) else {
                let at = h.due.partition_point(|d| d.poll < poll);
                h.due.insert(
                    at,
                    Due {
                        conn: *conn,
                        poll,
                        at: now,
                        seen: moves,
                        quiet: 0,
                        last: looks,
                    },
                );
                return false;
            };
            let Some(d) = h.due.get_mut(i) else {
                return true;
            };
            d.last = looks;
            if d.seen != moves {
                d.seen = moves;
                d.quiet = 0;
                return false;
            }
            d.quiet += 1;
            if i > 0 || d.quiet < QUIET {
                return false;
            }
            h.due.remove(i);
            true
        })
    }

    /// The writers whose polls came and that left the due without their
    /// turn ([`SendBuffers::turn`]), every host's so far: none, unless a
    /// writer's task stopped while its poll waited.
    pub(crate) fn evicted(&self) -> u64 {
        self.with(|x| x.hosts.values().map(|h| h.evicted).sum())
    }
}

/// The deadlines a host's polls drew a lateness for and those draws, the
/// host's streams' shared map ([`PacerTimers::draw`]). Bound: the
/// deadlines not yet past, a few `HOST_POLL`s' ms.
type Draws = Arc<Mutex<BTreeMap<Time, Duration>>>;

/// A host's frame writes, and the hold starts drawn at them
/// ([`PacerTimers::hold_start`]), which its streams and its frame writer
/// share (see the module docs).
#[derive(Clone, Debug, Default)]
pub(crate) struct HoldStarts(Arc<Mutex<HoldState>>);

#[derive(Debug, Default)]
struct HoldState {
    /// The instant of the host's last frame write and the time it was due
    /// at, in true time ...
    frame: Option<(Time, Time)>,
    /// ... the last instant a hold start, or with the pass start a pass
    /// start, was drawn for, with the start ...
    drawn: Option<(Time, Duration)>,
    /// ... and with the pass start, the last a held write's own hold start
    /// was drawn for, with the start.
    held: Option<(Time, Duration)>,
}

impl HoldStarts {
    /// The host's frame writer writes now a write due at `due`: the pass
    /// the write sets off runs at this instant.
    pub(crate) fn frame_written(&self, due: Time) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).frame = Some((sim_now(), due));
    }

    /// The instant of the host's last frame write.
    fn frame_at(&self) -> Option<Time> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .frame
            .map(|(at, _)| at)
    }

    /// How long past `now` a hold armed at `now`, or with the pass start a
    /// pass's write first tried at `now`, starts: at the instant of the
    /// host's last frame write, to `late`'s draw of `source` (the hold start
    /// or the pass start) past the write's due ms, drawn once for the
    /// instant, if that is later than `now`; at any other, none.
    fn start(&self, now: Time, late: &Lateness, source: Source) -> Duration {
        self.start_of(now, now, false, || late.draw(source, false))
    }

    /// With the pass start, how long past `now` a hold that a write of the
    /// pass set off by the frame write at instant `frame` met at its check
    /// at `now` starts: where `frame` is the instant of the host's last
    /// frame write, to `late`'s draw of the held write's own hold start past
    /// the write's due ms, drawn once for the pass, if that is later than
    /// `now`; at any other, or on a host that draws none, none.
    fn held_start(&self, frame: Time, now: Time, late: &Lateness) -> Duration {
        self.start_of(frame, now, true, || {
            late.draw_held().unwrap_or(Duration::ZERO)
        })
    }

    /// How long past `now` the start that `draw` draws once for the pass of
    /// the frame write at instant `frame` (its held writes' if `held`) is,
    /// past the write's due ms, where `frame` is the host's last.
    fn start_of(
        &self,
        frame: Time,
        now: Time,
        held: bool,
        draw: impl FnOnce() -> Duration,
    ) -> Duration {
        let mut x = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let x = &mut *x;
        let Some((at, due)) = x.frame.filter(|&(at, _)| at == frame) else {
            return Duration::ZERO;
        };
        let drawn = if held { &mut x.held } else { &mut x.drawn };
        let d = match *drawn {
            Some((t, d)) if t == at => d,
            _ => {
                let d = draw();
                *drawn = Some((at, d));
                d
            }
        };
        (due.truncate(Time::PRECISION) + d - now).max(Duration::ZERO)
    }
}

/// How a host's held channel writers poll its pacer (see the module docs).
#[derive(Clone, Debug, Default)]
pub(crate) struct PacerTimers {
    /// The host's lateness stream, whose host pacer model each poll's
    /// timer draws from as it is armed, and its draws; `None`: on time.
    late: Option<(Lateness, Draws)>,
    /// The writers whose polls come at one instant take turns.
    turns: bool,
    /// The host's lateness stream, whose hold start model a hold its frame
    /// writer's pass meets draws from, and the host's frame writes; `None`:
    /// every hold arms its first poll at once.
    hold: Option<(Lateness, HoldStarts)>,
    /// With `hold`, every write of a pass waits for its start, drawn from
    /// the stream's pass start model, not only a held one
    /// ([`Scenario::pacer_pass_start`](crate::Scenario::pacer_pass_start)).
    pass: bool,
    /// The host's timer log, and how far its node's clock reads ahead of
    /// true time.
    log: Option<(TimerSink, Duration)>,
    /// A browser host's page clock within the step
    /// ([`Scenario::page_writes`](crate::Scenario::page_writes)).
    page: Option<PageClock>,
}

/// What a browser page's worker takes for the data channel messages it
/// sends at one instant of the scheduler's step, as a Chromium seed's
/// link log has them on the testbed (halve-7-20 on c8a, its writes 20 to
/// 70 s in, clustered where they begin under 300 µs apart): a pass's
/// first `send` returns about 7 µs after it began and each later one
/// about 3; the next write begins 35 µs after the pass's first began and
/// 10 µs after each later one, the node task's hand-offs and the next
/// writer's check between. A pass's writes so spread over 10 to 120 µs
/// (a 2-write pass's 40 µs, a 12-write pass's 118), where the step would
/// put them all at its instant.
const PAGE_SEND_FIRST: Duration = Duration::from_micros(7);
const PAGE_SEND: Duration = Duration::from_micros(3);
/// ... the worker's work from a `send`'s return to the next write's begin,
/// after the pass's first and after each later one.
const PAGE_GAP_FIRST: Duration = Duration::from_micros(28);
const PAGE_GAP: Duration = Duration::from_micros(7);

/// A browser host's page clock within the scheduler's step
/// ([`Scenario::page_writes`](crate::Scenario::page_writes)): turmoil runs
/// every task of an instant at its time, where a browser's worker runs
/// the writes of its pass one after another, each `send` and the work
/// before the next taking its time ([`PAGE_SEND`], [`PAGE_GAP`]). Each
/// message the page sends at an instant begins past the instant by the
/// sends made at it before and the work between, and its segments are
/// stamped with that time, which the WAN scheduler hands its uplink at
/// among the walk's events. The link log's records at the instant
/// (the writes' begins, checks, holds and ends, the node task's hand-offs)
/// read it: a write's end its `send`'s return, every other the work after
/// it. The checks read the amount as the page counts it at the pass, as a
/// browser's do: its stack's answers come as tasks, which run between
/// the worker's tasks, not within the pass's microtasks. A write the page
/// makes at the instant on a channel it doesn't pace takes no time: it
/// ends where it begins. Firefox's page is assumed to take Chromium's
/// times; only the Chromium seed's link log was measured. Nothing bounds
/// the clock by the step: sends past its end (a pass of some hundred at a
/// 1 ms step, a quarter that at the default 250 µs) stamp their records
/// past it, where the WAN scheduler hands their segments over at the
/// step's end.
///
/// With [`Scenario::page_answers`](crate::Scenario::page_answers), a
/// writer that its stack's answer frees from its own cap
/// ([`SendBuffers::answered`]) resumes past the answer's time within the
/// step rather than at the next step's instant, as Chromium's does: Blink
/// posts each answer to the page's thread as a task of its own
/// (third_party/blink/renderer/modules/peerconnection/rtc_data_channel.cc,
/// `Observer::OnBufferedAmountChange`), which takes it off the page's
/// `bufferedAmount` and fires `bufferedamountlow` (`OnBufferedAmountChangeImpl`),
/// whose handler frees the writer (strims-wasm's `DcSocket::send`) in its
/// microtasks. The page takes the answer once its worker is free, when
/// the answer comes or past the work it was doing then
/// ([`PageClock::take`]; a hold's work [`PAGE_GAP`] past its check), and
/// the writer's send begins [`PAGE_ANSWER_BUSY`] or [`PAGE_ANSWER_IDLE`]
/// later. turmoil runs the writer at the next step's instant: its work
/// there (its link's records, its connection's sends) reads the clock
/// from that begin ([`PageClock::resume`]), the instant's other work
/// following it, never earlier than the page's last.
#[derive(Clone, Debug, Default)]
pub(crate) struct PageClock(Arc<Mutex<PageState>>);

#[derive(Debug, Default)]
struct PageState {
    /// The instant of the page's last `send`, in true time, when its work
    /// at the instant began (the instant, or past a freed writer's work
    /// there), the time past that the send returned, how many it made at
    /// that instant, and whether the last one's write has yet to end.
    at: Option<Time>,
    origin: Time,
    end: Duration,
    sent: u32,
    open: bool,
    /// Whether the page takes its stack's answers within the step
    /// ([`Scenario::page_answers`](crate::Scenario::page_answers)) ...
    answers: bool,
    /// ... the work of the writer an answer freed, at the instant its task
    /// runs ([`PageClock::resume`]) ...
    answer: Option<AnswerWork>,
    /// ... when the page's worker is next free, in true time: past its
    /// last send by the work after it, past its last hold's check by
    /// [`PAGE_GAP`] ...
    free: Time,
    /// ... when it next takes an answer's task: past the last that freed a
    /// writer by that writer's first send ([`PageClock::freed`]) ...
    taken: Time,
    /// ... and the scheduler's step, within which a freed writer resumes.
    step: Duration,
}

/// The work at instant `at` of connection `conn`'s writer (its link `link`
/// in the link log), freed by its stack's answer: begun at `from`, its
/// last send returned `end` past it, `sent` sends, the last one's write
/// open if `open`.
#[derive(Debug)]
struct AnswerWork {
    conn: ConnKey,
    link: Option<u64>,
    at: Time,
    from: Time,
    end: Duration,
    sent: u32,
    open: bool,
}

impl AnswerWork {
    fn next(&self) -> Time {
        if self.sent == 0 {
            self.from
        } else {
            self.from + self.end + PAGE_GAP
        }
    }
}

/// What a Chromium page takes, from taking the answer that frees a writer
/// held on its own cap (its `bufferedamountlow`) to that writer's `send`'s
/// begin, as the testbed's seed's link log has them (pph's halve-7-20 on
/// c8a, node 0, 31 to 70 s, at the page's 5 µs grain): an answer that
/// came while the page was busy, taken as its work ended, has the send
/// return 0-10 µs after the event (5 at the median, holds under a ms); one
/// that came to an idle page, 10-24 µs (15). Each takes the send's
/// [`PAGE_SEND`] past this.
const PAGE_ANSWER_BUSY: Duration = Duration::from_micros(2);
const PAGE_ANSWER_IDLE: Duration = Duration::from_micros(12);

impl PageClock {
    /// A page clock, which takes its stack's answers within the step if
    /// `answers` ([`Scenario::page_answers`](crate::Scenario::page_answers)).
    /// `step` is the scheduler's ([`Scenario::tick`](crate::Scenario::tick)).
    pub(crate) fn new(answers: bool, step: Duration) -> PageClock {
        PageClock(Arc::new(Mutex::new(PageState {
            answers,
            step,
            ..PageState::default()
        })))
    }

    /// When the page's work at instant `now` begins: at it, or past the
    /// work of a writer an answer freed there.
    fn origin(x: &PageState, now: Time) -> Time {
        match &x.answer {
            Some(a) if a.at == now => now.max(a.next()),
            _ => now,
        }
    }

    /// When the page's work at instant `now` continues past its sends made
    /// there: past the last by the work after it, and past the work of a
    /// writer an answer freed there, which may have run between them.
    fn continues(x: &PageState, now: Time) -> Time {
        Self::origin(x, now).max(x.origin + x.end + gap(x.sent))
    }

    /// The page's time at true time `now`: past the instant by its sends
    /// made at it and the work after them, at the end (`done`) of the
    /// write whose send it made last that send's return. A record of an
    /// answer's freed writer's link reads its work's clock.
    fn at(&self, now: Time, done: bool, link: u64) -> Time {
        let mut x = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(a) = x
            .answer
            .as_mut()
            .filter(|a| a.at == now && a.link == Some(link))
        {
            if a.sent == 0 {
                return a.from;
            }
            let past = if done && std::mem::take(&mut a.open) {
                Duration::ZERO
            } else {
                PAGE_GAP
            };
            return a.from + a.end + past;
        }
        match x.at {
            Some(at) if at == now && x.sent > 0 => {
                let ends_send = done && std::mem::take(&mut x.open);
                if ends_send {
                    x.origin + x.end
                } else {
                    Self::continues(&x, now)
                }
            }
            _ => Self::origin(&x, now),
        }
    }

    /// When a message the page sent on `conn` at true time `now` would
    /// begin.
    fn next(&self, now: Time, conn: &ConnKey) -> Time {
        let x = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(a) = x.answer.as_ref().filter(|a| a.at == now && a.conn == *conn) {
            return a.next();
        }
        match x.at {
            Some(at) if at == now && x.sent > 0 => Self::continues(&x, now),
            _ => Self::origin(&x, now),
        }
    }

    /// The page sent a message on `conn` at true time `now`: when the send
    /// began ([`PageClock::next`]).
    fn send(&self, now: Time, conn: &ConnKey) -> Time {
        let mut x = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(a) = x.answer.as_mut().filter(|a| a.at == now && a.conn == *conn) {
            let begin = if a.sent == 0 {
                Duration::ZERO
            } else {
                a.end + PAGE_GAP
            };
            a.end = begin + PAGE_SEND;
            a.sent += 1;
            a.open = true;
            let (next, began) = (a.next(), a.from + begin);
            x.free = x.free.max(next);
            return began;
        }
        if x.at != Some(now) {
            let origin = Self::origin(&x, now);
            x.at = Some(now);
            x.origin = origin;
            x.end = Duration::ZERO;
            x.sent = 0;
            x.open = false;
        }
        let (begin, cost) = if x.sent == 0 {
            (Duration::ZERO, PAGE_SEND_FIRST)
        } else {
            (Self::continues(&x, now) - x.origin, PAGE_SEND)
        };
        x.end = begin + cost;
        x.sent += 1;
        x.open = true;
        let next = x.origin + x.end + gap(x.sent);
        x.free = x.free.max(next);
        x.origin + begin
    }

    /// Whether the page takes its stack's answers within the step.
    fn answers(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .answers
    }

    /// The stack answered at `at`: when the page takes the answer's task,
    /// at `at` or once its worker is free, if later, and whether it was
    /// busy then. The page runs its answers' tasks first in, first out,
    /// each freed writer's microtasks before the next
    /// ([`PageClock::freed`]).
    fn take(&self, at: Time) -> (Time, bool) {
        let x = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let free = x.free.max(x.taken);
        if free >= at {
            (free, true)
        } else {
            (at, false)
        }
    }

    /// The answer the page took last freed a writer whose `send` begins at
    /// `begin`: the page takes its next answer once that send returns.
    fn freed(&self, begin: Time) {
        let mut x = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        x.taken = x.taken.max(begin + PAGE_SEND);
    }

    /// Connection `conn`'s writer (its link `link` in the link log), freed
    /// by its stack's answer, resumes at instant `now` with its task begun
    /// at `from`: its work at the instant reads the clock from then, or
    /// from when the page's worker is free, if later. Returns when it
    /// begins, or `None` if `from` is a step or more before `now`, where
    /// the writer resumes at the instant.
    fn resume(&self, now: Time, conn: ConnKey, link: Option<u64>, from: Time) -> Option<Time> {
        let mut x = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if from + x.step <= now {
            return None;
        }
        let from = from.max(x.free);
        x.answer = Some(AnswerWork {
            conn,
            link,
            at: now,
            from,
            end: Duration::ZERO,
            sent: 0,
            open: false,
        });
        Some(from)
    }

    /// The page held a write on `conn` at true time `now`: its worker is
    /// busy until [`PAGE_GAP`] past the check.
    fn held(&self, now: Time, conn: &ConnKey) {
        let at = self.next(now, conn);
        let mut x = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        x.free = x.free.max(at + PAGE_GAP);
    }

    /// `inner`, its records made with no time stamped by the page's clock.
    pub(crate) fn sink(&self, inner: LinkSink) -> LinkSink {
        let page = self.clone();
        LinkSink(Arc::new(move |mut r: strims_node::event::LinkRecord| {
            if r.at.is_none() {
                r.at = Some(page.at(sim_now(), matches!(r.event, LinkEvent::Done), r.link));
            }
            (inner.0)(r)
        }))
    }
}

/// The worker's work after a pass's `sent`th `send` (from 1).
fn gap(sent: u32) -> Duration {
    if sent == 1 { PAGE_GAP_FIRST } else { PAGE_GAP }
}

impl PacerTimers {
    /// A host's polls: on a `browser`, `late` as its stream draws them
    /// (`None`: on time), in turn if `turns`, and with `hold` the holds its
    /// frame writer's passes meet starting as its stream draws them, and if
    /// `pass` every write of those passes; else every writer's on time, at
    /// once and none in turn; and with `log`, each poll a timer of the
    /// host's log, by its node's clock, `offset` ahead of true time.
    pub(crate) fn new(
        browser: bool,
        late: Option<Lateness>,
        turns: bool,
        hold: Option<(Lateness, HoldStarts)>,
        pass: bool,
        log: Option<TimerSink>,
        offset: Duration,
    ) -> PacerTimers {
        let hold = hold.filter(|_| browser);
        PacerTimers {
            late: late.filter(|_| browser).map(|l| (l, Arc::default())),
            turns: turns && browser,
            pass: pass && hold.is_some(),
            hold,
            log: log.map(|l| (l, offset)),
            page: None,
        }
    }

    /// With `page`, a browser host's page clock, its channels' messages
    /// sent by it.
    pub(crate) fn with_page(mut self, page: Option<PageClock>) -> PacerTimers {
        self.page = page;
        self
    }

    /// How long past `now` a pass's hold at `now`, or with the pass start
    /// its write first tried at `now`, starts ([`HoldStarts::start`]).
    fn hold_start(&self, now: Time) -> Duration {
        let source = if self.pass {
            Source::Pass
        } else {
            Source::Hold
        };
        self.hold.as_ref().map_or(Duration::ZERO, |(late, starts)| {
            starts.start(now, late, source)
        })
    }

    /// Whether the host's held writes draw hold starts of their own in a
    /// pass: with the pass start, on a Chromium host without the timer
    /// probe ([`Lateness::draws_held`]).
    fn draws_held(&self) -> bool {
        self.pass
            && self
                .hold
                .as_ref()
                .is_some_and(|(late, _)| late.draws_held())
    }

    /// With the pass start, how long past `now` a hold that a write of the
    /// pass set off by the frame write at instant `frame` met at its check
    /// at `now` starts: at the later of the pass's start, `now`, and its
    /// own hold start past the write's due ms, drawn once for the pass
    /// ([`HoldStarts::held_start`]).
    fn held_start(&self, frame: Time, now: Time) -> Duration {
        self.hold.as_ref().map_or(Duration::ZERO, |(late, starts)| {
            starts.held_start(frame, now, late)
        })
    }

    /// How late a poll armed for `deadline` fires: as late as the polls
    /// armed for it before (by the host's clock, so the writers held in one
    /// pass), else a new draw. The deadlines already past leave the map.
    fn draw(&self, deadline: Time) -> Duration {
        let Some((late, draws)) = &self.late else {
            return Duration::ZERO;
        };
        let mut draws = draws.lock().unwrap_or_else(PoisonError::into_inner);
        let now = sim_now();
        while draws.first_key_value().is_some_and(|(&d, _)| d < now) {
            draws.pop_first();
        }
        *draws
            .entry(deadline)
            .or_insert_with(|| late.draw(Source::Pacer, false))
    }

    /// Hands the timer log a poll armed at `armed` that reads the load at
    /// `fired`, both true time, a re-poll if `repoll`.
    fn record(&self, armed: Time, fired: Time, repoll: bool) {
        if let Some((sink, offset)) = &self.log {
            let armed = armed + *offset;
            (sink.0)(TimerRecord {
                source: TimerSource::Pacer,
                armed,
                deadline: armed.truncate(Time::PRECISION) + HOST_POLL,
                fired: fired + *offset,
                requested: HOST_POLL,
                repoll: Some(repoll),
            });
        }
    }
}

/// turmoil's sockets, with send buffers when `buffers` is set.
#[derive(Clone, Debug, Default)]
pub(crate) struct SimNet {
    buffers: Option<SendBuffers>,
    /// The run's WAN model, for the capture's link probes.
    wan: Option<SharedWan>,
    /// [`Scenario::tcp_segment`](crate::Scenario::tcp_segment).
    segment: Option<usize>,
    /// [`HostSpec::rtc_stack`](crate::HostSpec::rtc_stack), under the
    /// window model.
    rtc_stack: Option<crate::wan::SctpProfile>,
    /// A browser's link-setup draws
    /// ([`Scenario::link_setup_draws`](crate::Scenario::link_setup_draws)).
    setup_draws: Option<crate::world::HostSetupDraws>,
    /// Its page's offer times
    /// ([`Scenario::page_timing`](crate::Scenario::page_timing)) and its
    /// rank among the hosts of its kind, which picks its among them.
    page_timing: crate::spec::PageTiming,
    page_rank: usize,
    /// How the host's held channel writers poll its pacer.
    pacer: PacerTimers,
    /// The testbed host's vCPUs, where a native host's link setups take its
    /// thread's time on them ([`crate::setup_cost`]).
    setup_cpus: Option<(Arc<crate::setup_cost::HostCpus>, usize)>,
}

impl SimNet {
    pub fn new(buffers: Option<SendBuffers>) -> SimNet {
        SimNet {
            buffers,
            wan: None,
            segment: None,
            rtc_stack: None,
            setup_draws: None,
            page_timing: crate::spec::PageTiming::default(),
            page_rank: 0,
            pacer: PacerTimers::default(),
            setup_cpus: None,
        }
    }

    /// The host's link setups take its thread's time on the testbed host's
    /// vCPUs `cpus` as host `h` ([`crate::setup_cost`]), where it has them.
    pub(crate) fn with_setup_cpus(
        self,
        cpus: Option<(Arc<crate::setup_cost::HostCpus>, usize)>,
    ) -> SimNet {
        SimNet {
            setup_cpus: cpus,
            ..self
        }
    }

    /// The host's page makes its offers at `timing`'s times, those of
    /// rank `rank` among the hosts of its kind.
    pub fn with_page_timing(self, timing: crate::spec::PageTiming, rank: usize) -> SimNet {
        SimNet {
            page_timing: timing,
            page_rank: rank,
            ..self
        }
    }

    /// The host's links draw their setups from `draws`.
    pub fn with_setup_draws(self, draws: Option<crate::world::HostSetupDraws>) -> SimNet {
        SimNet {
            setup_draws: draws,
            ..self
        }
    }

    /// The host's held channel writers poll its pacer as `pacer` has it.
    pub fn with_pacer(self, pacer: PacerTimers) -> SimNet {
        SimNet { pacer, ..self }
    }

    /// The node's WebRTC connections are data channels sent as `stack`
    /// sends ([`Net::models_channels`]); `None`: str0m over UDP.
    pub fn with_rtc_stack(self, stack: Option<crate::wan::SctpProfile>) -> SimNet {
        SimNet {
            rtc_stack: stack,
            ..self
        }
    }

    /// Splits TCP writes into pieces of at most `segment` bytes.
    pub fn with_segment(self, segment: Option<usize>) -> SimNet {
        SimNet { segment, ..self }
    }

    /// `stream`'s connection carries a modelled data channel from now on,
    /// buffering `cap` bytes at most and sent as `profile` sends (see the
    /// module docs and the WAN scheduler), unpaced. Returns the
    /// connection, or `None` without send buffers and the WAN model.
    pub fn open_channel_as(
        &self,
        stream: &SimTcpStream,
        cap: u64,
        profile: SctpProfile,
    ) -> Option<ConnKey> {
        let ((key, b), wan) = (stream.conn.as_ref()?, self.wan.as_ref()?);
        let mut guard = wan.lock();
        let sched = guard.as_mut()?;
        b.open_channel(*key, cap, &profile);
        sched.open_channel(*key, profile);
        Some(*key)
    }

    pub(crate) fn buffers(&self) -> Option<SendBuffers> {
        self.buffers.clone()
    }

    pub(crate) fn wan(&self) -> Option<SharedWan> {
        self.wan.clone()
    }

    /// Lets the capture's link probes read `wan`.
    pub fn with_wan(self, wan: SharedWan) -> SimNet {
        SimNet {
            wan: Some(wan),
            ..self
        }
    }

    fn wrap(&self, stream: turmoil::net::TcpStream) -> SimTcpStream {
        let conn = match (&self.buffers, stream.local_addr(), stream.peer_addr()) {
            (Some(b), Ok(local), Ok(peer)) => {
                b.with(|x| x.conns.insert((local, peer), Conn::default()));
                Some(((local, peer), b.clone()))
            }
            _ => None,
        };
        SimTcpStream {
            inner: stream,
            conn,
            segment: self.segment,
            host_poll: None,
            pacer: self.pacer.clone(),
            armed: None,
            repolls: false,
            due: false,
            write_at: None,
            freed_at: None,
            hold_wait: None,
            waits_pass: false,
            pass_of: None,
        }
    }
}

/// A link's connection as the model holds it, for the capture.
#[derive(Debug)]
struct SimProbe {
    conn: ConnKey,
    buffers: Option<SendBuffers>,
    wan: Option<SharedWan>,
}

impl LinkProbe for SimProbe {
    /// Reads the model at true time: the node's `now` is off it by the
    /// node's clock lead, the run's epoch phase
    /// ([`Scenario::epoch_phase`](crate::Scenario::epoch_phase)) plus its
    /// skew ([`Scenario::clock_skew`](crate::Scenario::clock_skew)).
    fn sample(&mut self, _: Time) -> Option<CaptureSample> {
        let now = sim_time(turmoil::sim_elapsed().unwrap_or_default());
        let (unsent, lowat) = self
            .buffers
            .as_ref()
            .and_then(|b| b.conn(self.conn))
            .unwrap_or((0, None));
        let s = self
            .wan
            .as_ref()
            .and_then(|w| w.lock().as_ref().map(|s| s.conn_state(self.conn, now)))
            .unwrap_or_default();
        Some(CaptureSample::SimConn {
            unsent,
            lowat,
            cwnd: s.cwnd,
            ssthresh: s.ssthresh,
            in_flight: s.in_flight,
            pending: s.pending,
            uplink_queue: s.uplink_queue,
            uplink_rate: s.uplink_rate,
        })
    }

    /// What a node would read of the connection's socket: a TCP socket's
    /// unsent bytes, a data channel's buffered amount as its stack gives it
    /// to its writer, with its flight where the stack counts it.
    fn unsent(&mut self, _: Time) -> Option<u64> {
        self.buffers.as_ref()?.held(self.conn)
    }
}

/// `conn`'s buffered amount fell at `at`: the writer to wake once the
/// amount is under half its cap, or a paced writer's waiting on its own cap
/// once it is at its mark. One its host holds, and the other channels its
/// host holds, wait for their poll.
fn release(b: &mut Buffers, conn: ConnKey, at: Time) -> Option<Waker> {
    let c = b.conns.get_mut(&conn)?;
    let (cap, _) = c.channel?;
    let buffered = c.amount();
    if c.pacer.is_some() {
        // The browser's `bufferedamountlow`: the amount fell to the
        // threshold from above.
        if c.above
            && buffered <= c.threshold
            && let Some((link, sink)) = &c.log
        {
            sink.record_at(
                *link,
                at,
                LinkEvent::Low {
                    source: SampleSource::Model,
                    buffered,
                },
            );
        }
        c.above = buffered > c.threshold;
    }
    match c.pacer {
        // A browser waiting on its own cap wakes as the amount falls to its
        // mark, and reads it at its check; one its host holds sleeps until
        // its poll.
        Some(_) if c.waker.is_some() && c.waits && buffered <= c.low => c.waker.take(),
        Some(_) => None,
        None if 2 * buffered < cap => c.waker.take(),
        None => None,
    }
}

/// The check of data channel `key`'s writer at `now`, as a browser's
/// `DcSocket::send` makes it at each turn of its loop: its own pacer first,
/// which a refusal waits on; then its host's ([`HostHold::check`], as the
/// browser's), which holds the write once and whose load the writer then
/// reads against its hold's mark at each poll, sending once it is there.
/// `waker` wakes the writer left waiting. The link log gets each check's
/// reading and each hold, as the browser's.
fn check(x: &mut Buffers, key: &ConnKey, now: Time, waker: &Waker) -> ChannelWrite {
    let Buffers { conns, hosts, .. } = x;
    let Some(c) = conns.get_mut(key) else {
        return ChannelWrite::Go;
    };
    let Some((cap, _)) = c.channel else {
        return ChannelWrite::Go;
    };
    c.waker = None;
    let buffered = c.amount();
    // Every check of a paced channel moves its host, which a due poll
    // waits out ([`QUIET`]).
    if c.pacer.is_some()
        && let Some(h) = hosts.get_mut(&key.0.ip())
    {
        h.moves += 1;
    }
    // A writer its stack's answer freed runs its check past the answer
    // ([`PageClock::resume`]): in the step after it, else not at all.
    let page = c.page.clone();
    let resumed = c
        .resume
        .take()
        .zip(page.as_ref())
        .and_then(|(from, p)| p.resume(now, *key, c.log.as_ref().map(|(l, _)| *l), from));
    let instant = now;
    let now = page_time(resumed.unwrap_or(now));
    let page_held = |key: &ConnKey| {
        if let Some(p) = &page {
            p.held(instant, key);
        }
    };
    let may = match &mut c.pacer {
        Some(p) => {
            p.observe(now, buffered as usize);
            c.low = p.low_mark(now, cap as usize) as u64;
            let may = p.may_write(now, buffered as usize, cap as usize);
            c.waits = !may;
            if !may {
                c.threshold = c.low;
                c.above = buffered > c.threshold;
            }
            may
        }
        None => buffered < cap,
    };
    let paced = c.pacer.is_some();
    c.record(LinkEvent::Checked {
        source: SampleSource::Model,
        buffered,
        low: (paced && !may).then_some(c.low),
    });
    if !may {
        c.waker = Some(waker.clone());
        c.record(LinkEvent::Held(WriteWait::Channel));
        page_held(key);
        return ChannelWrite::Wait;
    }
    let mut hold = c.hold;
    let Some(h) = hosts.get_mut(&key.0.ip()).filter(|_| paced) else {
        return ChannelWrite::Go;
    };
    let sum = h.sum(conns, now);
    let checked = hold.check(now, &mut h.pacer, &sum);
    let Some(c) = conns.get_mut(key) else {
        return ChannelWrite::Go;
    };
    c.hold = hold;
    let HostCheck::Poll { repoll } = checked else {
        return ChannelWrite::Go;
    };
    c.waker = Some(waker.clone());
    if !repoll {
        c.record(LinkEvent::Held(WriteWait::Host));
    }
    page_held(key);
    ChannelWrite::Held
}

/// The simulation's time, as the scheduler's and the hosts' clocks read
/// it (outside a host, the run's start).
fn sim_now() -> Time {
    sim_time(turmoil::sim_elapsed().unwrap_or_default())
}

/// The time a browser's writer hands its pacers at `now`: strims-wasm's
/// `clock::now`, `Date.now()`'s whole ms as the page's turn first read
/// it, at its checks and its writes alike. The pacers take a round trip
/// as the time from a write to the reading that shows it drained, and a
/// rate over the time between two readings, so a finer clock would give
/// them round trips under a ms and readings between ms, which the page's
/// never does.
fn page_time(now: Time) -> Time {
    now.truncate(Time::PRECISION)
}

/// A turmoil TCP stream whose writes wait while its unsent bytes reach
/// its `TCP_NOTSENT_LOWAT`.
#[derive(Debug)]
pub(crate) struct SimTcpStream {
    inner: turmoil::net::TcpStream,
    conn: Option<(ConnKey, SendBuffers)>,
    segment: Option<usize>,
    /// While the host's pacer holds a channel's writer: when it reads the
    /// host's load again ([`HOST_POLL`] on, and its lateness) ...
    host_poll: Option<Pin<Box<tokio::time::Sleep>>>,
    /// ... how the host's writers poll ...
    pacer: PacerTimers,
    /// ... the poll's arming, in true time, its place among the host's
    /// ([`SendBuffers::arm_poll`]) and whether it is a re-poll (the
    /// timer log's `repoll`) ...
    armed: Option<(Time, u64, bool)>,
    /// ... whether the write's hold has armed a poll: the host refused it
    /// at a check, and only its going ends the hold, so every later poll
    /// is one its predecessor's fire re-arms (a wait on the channel's own
    /// cap between included, as the browser's writer keeps its hold's mark
    /// across one) ...
    repolls: bool,
    /// ... and whether it came, the writer waiting for its turn to read the
    /// load ([`SendBuffers::turn`]).
    due: bool,
    /// The instant the write in progress first tried to go, and the last
    /// instant a poll's turn freed the writer: a pass's hold is a write the
    /// node's pass handed it at its host's frame write, its first try, by a
    /// writer no poll freed then (see the module docs) ...
    write_at: Option<Time>,
    freed_at: Option<Time>,
    /// ... which waits for its start before its log's events go and its
    /// first poll is armed; with the pass start, a pass's write, held or
    /// not, waits for it before its check ...
    hold_wait: Option<Pin<Box<tokio::time::Sleep>>>,
    /// ... the pass start's wait, not a hold's; and on a host whose held
    /// writes draw hold starts of their own ([`PacerTimers::draws_held`]),
    /// the instant of the frame write whose pass's write this is, until its
    /// check, whose hold starts at its own hold start if that is later.
    waits_pass: bool,
    pass_of: Option<Time>,
}

/// What a channel's writer does now ([`SendBuffers::channel_write`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChannelWrite {
    Go,
    /// For its own amount to fall to its mark.
    Wait,
    /// For its next host poll ([`HOST_POLL`]), to read the host's load
    /// against its hold's mark.
    Held,
}

impl Drop for SimTcpStream {
    fn drop(&mut self) {
        if let Some((key, b)) = &self.conn {
            b.close(*key);
        }
    }
}

impl AsyncRead for SimTcpStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl SendBuffers {
    /// For data channel `key`'s writer at `now`, whether a write may go, or
    /// what the writer, left waiting, waits for (`waker` wakes it). A
    /// writer that waits checks again only once woken: at its own mark (by
    /// [`release`]), or at its host poll ([`SendBuffers::host_poll`]).
    fn channel_write(&self, key: &ConnKey, now: Time, waker: &Waker) -> Option<ChannelWrite> {
        self.with(|x| {
            let c = x.conns.get_mut(key)?;
            c.channel?;
            if c.waker.is_some() {
                c.waker = Some(waker.clone());
                return Some(if c.hold.is_held() && !c.waits {
                    ChannelWrite::Held
                } else {
                    ChannelWrite::Wait
                });
            }
            Some(check(x, key, now, waker))
        })
    }

    /// The link log's events of paced channel `key`'s next check wait for
    /// [`SendBuffers::flush_log`] (a check that may begin a pass's hold).
    fn defer_log(&self, key: &ConnKey) {
        self.with(|x| {
            if let Some(c) = x.conns.get_mut(key)
                && c.pacer.is_some()
            {
                c.deferred = Some(Vec::new());
            }
        });
    }

    /// Hands the link log the events `key`'s check deferred, now: after a
    /// `began` of that many bytes, if given, as the browser's writer begins
    /// its write at the hold's start.
    fn flush_log(&self, key: &ConnKey, began: Option<usize>) {
        self.with(|x| {
            if let Some(c) = x.conns.get_mut(key)
                && let Some(events) = c.deferred.take()
            {
                c.record_all(began.map(LinkEvent::Began).into_iter().chain(events));
            }
        });
    }

    /// Whether `key` is a node's data channel, its writer paced.
    fn paced(&self, key: &ConnKey) -> bool {
        self.with(|x| x.conns.get(key).is_some_and(|c| c.pacer.is_some()))
    }

    /// Hands the link log `key`'s write of `bytes` begun again, now, as the
    /// browser's writer begins it at its pass's start: the log takes the
    /// later begin for the write's, its checks and holds from there.
    fn began(&self, key: &ConnKey, bytes: usize) {
        self.with(|x| {
            if let Some(c) = x.conns.get_mut(key) {
                c.record(LinkEvent::Began(bytes));
            }
        });
    }

    /// The host poll of `key`'s writer, which its host held, came at `now`:
    /// it checks again.
    fn host_poll(&self, key: &ConnKey, now: Time, waker: &Waker) -> Option<ChannelWrite> {
        self.with(|x| {
            x.conns.get_mut(key)?.channel?;
            Some(check(x, key, now, waker))
        })
    }

    /// Data channel `key`'s writer handed it `n` bytes of a message at
    /// `now`, the message's last if `end`, its page's `send` begun at
    /// `page` past the instant: they are unsent, stamped with the host's
    /// order, and its pacers count them.
    pub(crate) fn wrote(&self, key: &ConnKey, n: usize, end: bool, now: Time, page: Option<Time>) {
        self.with(|x| {
            let stamp = x.stamp;
            x.stamp += 1;
            if let Some(c) = x.conns.get_mut(key) {
                c.unsent = c.unsent.saturating_add(n as u64);
                // A page that counts the amount adds the message to its
                // last reading.
                if let Some(s) = &mut c.shown {
                    *s = s.saturating_add(n as u64);
                }
                c.above = c.amount() > c.threshold;
                c.writes.push_back((stamp, end, c.shown.is_some(), page));
                // A writer an answer freed sends before the instant
                // ([`PageClock::resume`]), its pacers reading its time.
                let now = page_time(page.filter(|&p| p < now).unwrap_or(now));
                if let Some(p) = &mut c.pacer {
                    p.wrote(now, n);
                    if let Some(h) = x.hosts.get_mut(&key.0.ip()) {
                        h.pacer.wrote(now, n);
                        h.moves += 1;
                    }
                }
            }
        });
    }
}

impl SimTcpStream {
    /// Its connection's key in the WAN model, `None` without the send
    /// buffers' model.
    pub(crate) fn conn_key(&self) -> Option<ConnKey> {
        self.conn.as_ref().map(|&(key, _)| key)
    }

    /// For a data channel's connection, whether a write may go now, or
    /// what the writer, left waiting, waits for: at its host poll, if
    /// `polled`, a check.
    fn channel_write(&self, cx: &Context<'_>, polled: bool) -> Option<ChannelWrite> {
        let (key, b) = self.conn.as_ref()?;
        if polled {
            b.host_poll(key, sim_now(), cx.waker())
        } else {
            b.channel_write(key, sim_now(), cx.waker())
        }
    }

    /// Whether the writer, whose host poll came, reads the host's load now:
    /// at once, but with [`PacerTimers::turns`] at its turn
    /// ([`SendBuffers::turn`]), which it otherwise yields to the host's
    /// other tasks for. One that reads it hands the timer log its poll.
    fn poll_due(&mut self, cx: &Context<'_>) -> bool {
        if let (true, Some((key, b)), Some((_, poll, _))) =
            (self.pacer.turns, &self.conn, self.armed)
            && !b.turn(key, poll, sim_now())
        {
            cx.waker().wake_by_ref();
            return false;
        }
        self.due = false;
        if let Some((armed, _, repoll)) = self.armed.take() {
            self.pacer.record(armed, sim_now(), repoll);
        }
        true
    }

    /// Arms the held writer's host poll, unless it has one armed:
    /// [`HOST_POLL`] from now, and as late as the host's pacer timers draw
    /// it; its hold's first, or a re-poll once the hold has armed one.
    /// Neither the draw nor the turns read which.
    fn arm_poll(&mut self, cx: &mut Context<'_>) {
        if self.host_poll.is_none() {
            let now = sim_now();
            // The page's clock reads whole ms.
            let deadline = now.truncate(Time::PRECISION) + HOST_POLL;
            let late = self.pacer.draw(deadline);
            let poll = match (&self.conn, self.pacer.turns) {
                (Some((key, b)), true) => b.arm_poll(key),
                _ => 0,
            };
            let repoll = std::mem::replace(&mut self.repolls, true);
            self.armed = Some((now, poll, repoll));
            let wait = (deadline + late - now).to_std().unwrap_or_default();
            self.host_poll = Some(Box::pin(tokio::time::sleep(wait)));
        }
        if let Some(poll) = &mut self.host_poll {
            let _ = poll.as_mut().poll(cx);
        }
    }

    /// Whether the write's check now may begin a pass's hold: with the
    /// host's hold starts, at its frame write, the write's first try, by a
    /// writer no poll freed at this instant.
    fn pass_check(&self, now: Time) -> bool {
        self.pacer.hold.is_some()
            && self.write_at == Some(now)
            && self.freed_at != Some(now)
            && self
                .pacer
                .hold
                .as_ref()
                .is_some_and(|(_, starts)| starts.frame_at() == Some(now))
    }

    /// Whether a pass's write waits for the pass's start before its check,
    /// held or not: with the pass start, on a paced channel.
    fn pass_waits(&self) -> bool {
        self.pacer.pass && self.conn.as_ref().is_some_and(|(key, b)| b.paced(key))
    }

    /// Writes `buf` as a channel's message: as turmoil segments, the
    /// records its [`Chunking`] cuts, each stamped and unsent until the WAN
    /// scheduler sends it.
    fn write_message(&mut self, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let now = sim_now();
        // The page's clock moves on once the transport has taken a byte.
        let clock = self
            .pacer
            .page
            .clone()
            .filter(|_| self.conn.as_ref().is_some_and(|(key, b)| b.paced(key)));
        let key = self.conn.as_ref().map(|(key, _)| *key);
        let page = clock
            .as_ref()
            .zip(key.as_ref())
            .map(|(p, key)| p.next(now, key))
            .filter(|&at| at != now);
        let sent = |done: usize| {
            if let (Some(p), Some(key)) = (clock.as_ref().filter(|_| done > 0), key.as_ref()) {
                p.send(now, key);
            }
        };
        let mut done = 0;
        while done < buf.len() {
            let left = buf.len() - done;
            let len = self.conn.as_ref().map_or(left, |(key, b)| {
                b.with(|x| {
                    x.conns
                        .get(key)
                        .and_then(|c| c.channel.as_ref())
                        .map_or(left, |(_, ch)| ch.next(left))
                })
            });
            let piece = buf.get(done..done + len).unwrap_or_default();
            match Pin::new(&mut self.inner).poll_write(cx, piece) {
                Poll::Ready(Ok(n)) => {
                    if let Some((key, b)) = &self.conn {
                        b.wrote(key, n, done + n == buf.len(), now, page);
                    }
                    done += n;
                    if n < piece.len() {
                        break;
                    }
                }
                Poll::Ready(Err(e)) if done == 0 => return Poll::Ready(Err(e)),
                Poll::Ready(Err(_)) | Poll::Pending if done > 0 => break,
                other => return other,
            }
        }
        sent(done);
        Poll::Ready(Ok(done))
    }
}

impl AsyncWrite for SimTcpStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        if this
            .host_poll
            .as_mut()
            .is_some_and(|poll| poll.as_mut().poll(cx).is_ready())
        {
            this.host_poll = None;
            this.due = true;
        }
        let now = sim_now();
        // A pass's hold waits for its start, its check's log events with it;
        // with the pass start, a pass's write waits for it, and begins again
        // there.
        if let Some(wait) = &mut this.hold_wait {
            if wait.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
            this.hold_wait = None;
            if std::mem::take(&mut this.waits_pass) {
                if let Some((key, b)) = &this.conn {
                    b.began(key, buf.len());
                }
            } else {
                if let Some((key, b)) = &this.conn {
                    b.flush_log(key, Some(buf.len()));
                }
                this.arm_poll(cx);
                return Poll::Pending;
            }
        }
        let polled = this.due;
        if polled && !this.poll_due(cx) {
            return Poll::Pending;
        }
        if this.write_at.is_none() {
            this.write_at = Some(now);
        }
        let pass = !polled && this.pass_check(now);
        let waits = pass && this.pass_waits();
        if waits {
            this.pass_of = this.pacer.draws_held().then_some(now);
            let start = this.pacer.hold_start(now);
            if start > Duration::ZERO {
                let mut sleep = Box::pin(tokio::time::sleep(start.to_std().unwrap_or_default()));
                let _ = sleep.as_mut().poll(cx);
                this.hold_wait = Some(sleep);
                this.waits_pass = true;
                return Poll::Pending;
            }
        }
        let pass_of = this.pass_of.take();
        let pass = (pass && !waits) || pass_of.is_some();
        if pass && let Some((key, b)) = &this.conn {
            b.defer_log(key);
        }
        if let Some(write) = this.channel_write(cx, polled) {
            let start = match (write, pass_of) {
                (ChannelWrite::Held, Some(at)) => this.pacer.held_start(at, now),
                (ChannelWrite::Held, None) if pass => this.pacer.hold_start(now),
                _ => Duration::ZERO,
            };
            if pass
                && start <= Duration::ZERO
                && let Some((key, b)) = &this.conn
            {
                b.flush_log(key, None);
            }
            return match write {
                ChannelWrite::Go => {
                    this.host_poll = None;
                    this.armed = None;
                    this.repolls = false;
                    this.write_at = None;
                    if polled {
                        this.freed_at = Some(now);
                    }
                    this.write_message(cx, buf)
                }
                // Its own cap's wait: no poll.
                ChannelWrite::Wait => {
                    this.host_poll = None;
                    this.armed = None;
                    Poll::Pending
                }
                ChannelWrite::Held if start > Duration::ZERO => {
                    let wait = start.to_std().unwrap_or_default();
                    let mut sleep = Box::pin(tokio::time::sleep(wait));
                    let _ = sleep.as_mut().poll(cx);
                    this.hold_wait = Some(sleep);
                    Poll::Pending
                }
                ChannelWrite::Held => {
                    this.arm_poll(cx);
                    Poll::Pending
                }
            };
        }
        // The most this write may take: what the tail buffer has room for,
        // or below the mark a new buffer.
        let mut room = usize::MAX;
        if let Some((key, b)) = &this.conn {
            let take = b.with(|x| {
                let Some(c) = x.conns.get_mut(key) else {
                    return Some(u64::MAX);
                };
                let Some(lowat) = c.lowat else {
                    return Some(u64::MAX);
                };
                if c.waker.is_some() {
                    c.waker = Some(cx.waker().clone());
                    None
                } else if c.tail > 0 && c.tail < GSO_SEGMENT {
                    c.record(LinkEvent::Checked {
                        source: SampleSource::Model,
                        buffered: c.notsent(),
                        low: None,
                    });
                    Some(GSO_SEGMENT - c.tail)
                } else if c.notsent() >= lowat {
                    // Writable again under half the mark.
                    c.record(LinkEvent::Checked {
                        source: SampleSource::Model,
                        buffered: c.notsent(),
                        low: Some(lowat / 2),
                    });
                    c.waker = Some(cx.waker().clone());
                    None
                } else {
                    c.record(LinkEvent::Checked {
                        source: SampleSource::Model,
                        buffered: c.notsent(),
                        low: None,
                    });
                    c.tail = 0;
                    Some(GSO_SEGMENT)
                }
            });
            let Some(take) = take else {
                return Poll::Pending;
            };
            room = usize::try_from(take).unwrap_or(usize::MAX);
        }
        let n = this.segment.map_or(room, |n| n.max(1).min(room));
        let buf = buf.get(..buf.len().min(n)).unwrap_or(buf);
        let r = Pin::new(&mut this.inner).poll_write(cx, buf);
        if let (Poll::Ready(Ok(n)), Some((key, b))) = (&r, &this.conn) {
            b.with(|x| {
                let stamp = x.stamp;
                x.stamp += 1;
                if let Some(c) = x.conns.get_mut(key) {
                    c.unsent = c.unsent.saturating_add(*n as u64);
                    // A write takes whole packets of the room, a short
                    // one a packet (Linux's window counts packets).
                    let mss = crate::wan::MSS as u64;
                    let packets = (*n as u64).div_ceil(mss);
                    let early = if packets <= c.room {
                        *n as u64
                    } else {
                        c.room * mss
                    };
                    c.room -= packets.min(c.room);
                    c.early += early;
                    if c.lowat.is_some() {
                        c.tail = c.tail.saturating_add(*n as u64).min(c.notsent());
                    }
                    // A write is a whole message, if a channel later
                    // takes the connection.
                    c.writes.push_back((stamp, true, false, None));
                }
            });
        }
        r
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl Net for SimNet {
    type TcpStream = SimTcpStream;
    type TcpListener = turmoil::net::TcpListener;
    type UdpSocket = turmoil::net::UdpSocket;

    fn tcp_connect(&self, addr: String) -> impl Future<Output = io::Result<SimTcpStream>> + Send {
        let net = self.clone();
        async move {
            let s = TurmoilNet.tcp_connect(addr).await?;
            Ok(net.wrap(s))
        }
    }

    fn tcp_bind(&self, addr: String) -> impl Future<Output = io::Result<Self::TcpListener>> + Send {
        TurmoilNet.tcp_bind(addr)
    }

    async fn tcp_accept<'a>(
        &'a self,
        listener: &'a Self::TcpListener,
    ) -> io::Result<(SimTcpStream, SocketAddr)> {
        let (s, addr) = TurmoilNet.tcp_accept(listener).await?;
        Ok((self.wrap(s), addr))
    }

    fn tcp_listener_addr(&self, listener: &Self::TcpListener) -> io::Result<SocketAddr> {
        TurmoilNet.tcp_listener_addr(listener)
    }

    fn configure_tcp(&self, stream: &SimTcpStream, options: &TcpOptions) -> io::Result<()> {
        TurmoilNet.configure_tcp(&stream.inner, options)
    }

    /// With send buffers, the mark of `config` holds the stream's writes
    /// (see the module docs); without, nothing, as [`TurmoilNet`].
    fn configure_tcp_send_queue(
        &self,
        stream: &SimTcpStream,
        config: &TcpSocketConfig,
    ) -> io::Result<Option<u32>> {
        let (Some((key, b)), Some(lowat)) = (&stream.conn, config.notsent_lowat) else {
            return Ok(None);
        };
        b.with(|x| {
            if let Some(c) = x.conns.get_mut(key) {
                c.lowat = Some(u64::from(lowat));
            }
        });
        Ok(Some(lowat))
    }

    /// The connection hands the log its readings and holds (see the
    /// module docs).
    fn log_link(&self, stream: &SimTcpStream, link: u64, sink: LinkSink) {
        if let Some((key, b)) = &stream.conn {
            b.with(|x| {
                if let Some(c) = x.conns.get_mut(key) {
                    c.log = Some((link, sink));
                }
            });
        }
    }

    /// The model's view of the stream's connection: its send buffer, and
    /// with the WAN model, its window and its host's uplink.
    fn link_probe(&self, stream: &SimTcpStream, _ws: bool) -> Option<Box<dyn LinkProbe>> {
        let wan = self.wan.clone().filter(|w| w.lock().is_some());
        if self.buffers.is_none() && wan.is_none() {
            return None;
        }
        let conn = (
            stream.inner.local_addr().ok()?,
            stream.inner.peer_addr().ok()?,
        );
        Some(Box::new(SimProbe {
            conn,
            buffers: self.buffers.clone(),
            wan,
        }))
    }

    /// With send buffers, as a Linux node's or a browser's links are read.
    fn reads_unsent(&self) -> bool {
        self.buffers.is_some()
    }

    /// A modelled ICE check's, as the WAN scheduler timed it
    /// ([`Scheduler::take_check_rtt`](crate::wan::Scheduler::take_check_rtt)).
    fn connect_rtt(&self, stream: &SimTcpStream) -> Option<std::time::Duration> {
        let conn = (
            stream.inner.local_addr().ok()?,
            stream.inner.peer_addr().ok()?,
        );
        let rtt = self.wan.as_ref()?.lock().as_mut()?.take_check_rtt(conn)?;
        rtt.to_std()
    }

    /// As the WAN scheduler timed it
    /// ([`Scheduler::delivered`](crate::wan::Scheduler::delivered)).
    fn delivered_ago(&self, stream: &SimTcpStream) -> Option<std::time::Duration> {
        let conn = (
            stream.inner.local_addr().ok()?,
            stream.inner.peer_addr().ok()?,
        );
        let at = self.wan.as_ref()?.lock().as_ref()?.delivered(conn)?;
        (sim_now() - at).to_std()
    }

    /// The WAN scheduler sends them then
    /// ([`Scheduler::send_at`](crate::wan::Scheduler::send_at)).
    fn send_ago(&self, stream: &SimTcpStream, ago: std::time::Duration) {
        let (Ok(local), Ok(peer)) = (stream.inner.local_addr(), stream.inner.peer_addr()) else {
            return;
        };
        let Some(wan) = self.wan.as_ref() else {
            return;
        };
        if let Some(w) = wan.lock().as_mut() {
            w.send_at((local, peer), sim_now() - Duration::from(ago));
        }
    }

    fn models_channels(&self) -> bool {
        self.rtc_stack.is_some()
    }

    /// As the host's stack sends ([`SimNet::with_rtc_stack`]), unpaced
    /// while the stack's own flights set it up.
    fn open_channel(&self, stream: &SimTcpStream, cap: usize) -> bool {
        self.rtc_stack
            .is_some_and(|p| self.open_channel_as(stream, cap as u64, p).is_some())
    }

    /// The page's writer paces the channel from now on, its pacer and its
    /// host's seeing none of the setup's flights, as a browser's stack
    /// sends its DTLS records and SCTP's control chunks past the page's
    /// `DcSocket`; and its association's round trips start here, as
    /// dcSCTP's estimate takes no sample from its handshake.
    fn channel_up(&self, stream: &SimTcpStream) {
        let (Some((key, b)), Some(profile)) = (stream.conn.as_ref(), self.rtc_stack) else {
            return;
        };
        b.pace(*key, &profile);
        b.set_page(*key, stream.pacer.page.clone());
        if let Some(wan) = &self.wan
            && let Some(sched) = wan.lock().as_mut()
        {
            sched.channel_up(*key);
        }
    }

    /// str0m's channels stand for a native node's in-process ones. Its
    /// links hold a stream's burst below the runner (two 64 KiB MTUs each,
    /// past QoS), and the node writes each link's share into its channel in
    /// one go, link after link. On the testbed a native seed behind 20
    /// Mbit/s reads a busy share of 0-1 permille, its 250-ms writes leave
    /// it as one block of 280-310 kB within 5 ms, and its uplink's full
    /// queue drops the tail: the last links' channels lose whole bursts and
    /// wait out sctp-proto's timeout, a second, and their viewers prune the
    /// seed. A browser's buffers (one MTU and one message, two messages a
    /// pass) hold the burst in the runner and cut it finer.
    fn channels_in_process(&self) -> bool {
        self.rtc_stack.is_some_and(|p| p.native())
    }

    /// The host's stack's ([`SimNet::with_rtc_stack`]), as its profile's
    /// host ([`SctpProfile::host`](crate::wan::SctpProfile::host)):
    /// Chromium's, Firefox's, else str0m's, its page's offer times
    /// ([`SimNet::with_page_timing`]) in place of its own.
    fn link_setup(&self) -> LinkSetup {
        use crate::late::HostKind;
        let stack = match self.rtc_stack.map(|p| p.host) {
            Some(HostKind::Chromium) => LinkSetup::CHROMIUM,
            Some(HostKind::Firefox) => LinkSetup::FIREFOX,
            Some(HostKind::Native) | None => LinkSetup::STR0M,
        };
        self.page_timing.apply(stack, self.page_rank)
    }

    /// A native host's on a testbed host ([`SimNet::with_setup_cpus`]).
    fn setup_cost(&self, step: strims_node::SetupStep) -> strims_base::time::Duration {
        self.setup_cpus
            .as_ref()
            .map_or(strims_base::time::Duration::ZERO, |(c, _)| c.cost(step))
    }

    /// A native host's on a testbed host ([`SimNet::with_setup_cpus`]).
    fn dial_cost(&self) -> strims_base::time::Duration {
        self.setup_cpus
            .as_ref()
            .map_or(strims_base::time::Duration::ZERO, |(c, _)| c.dial_cost())
    }

    /// Its turns on the testbed host's vCPUs for its work
    /// ([`crate::setup_cost::HostCpus::run`]).
    fn setup_wait(&self, cpu: strims_base::time::Duration) -> impl Future<Output = ()> + Send {
        let cpus = self.setup_cpus.clone();
        async move {
            match cpus {
                Some((cpus, h)) => cpus.run(h, cpu).await,
                None => tokio::time::sleep(cpu.to_std().unwrap_or_default()).await,
            }
        }
    }

    /// A browser's ([`SimNet::with_setup_draws`]): its ticks a whole number
    /// of its stack's period past its phase in true time, the stream its
    /// own.
    fn setup_draws(&self) -> Option<strims_node::SetupDraws> {
        use rand_core::Rng;
        let crate::world::HostSetupDraws { phase, rng } = self.setup_draws.clone()?;
        let now = tokio::time::Instant::now();
        let tick_origin = self
            .link_setup()
            .tick
            .map(|t| t.as_nanos())
            .filter(|&t| t > 0)
            .and_then(|t| {
                let e = turmoil::sim_elapsed().unwrap_or_default().as_nanos();
                let since = (e + t - phase.as_nanos() % t) % t;
                now.checked_sub(std::time::Duration::from_nanos(u64::try_from(since).ok()?))
            })
            .unwrap_or(now);
        let uniform = Arc::new(move || {
            let x = rng.lock().unwrap_or_else(|e| e.into_inner()).next_u64();
            (x >> 11) as f64 / (1u64 << 53) as f64
        });
        Some(strims_node::SetupDraws {
            tick_origin,
            uniform,
        })
    }

    fn udp_bind(&self, addr: String) -> impl Future<Output = io::Result<Self::UdpSocket>> + Send {
        TurmoilNet.udp_bind(addr)
    }

    fn udp_send_to<'a>(
        &'a self,
        socket: &'a Self::UdpSocket,
        buf: &'a [u8],
        to: SocketAddr,
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        TurmoilNet.udp_send_to(socket, buf, to)
    }

    fn udp_recv_from<'a>(
        &'a self,
        socket: &'a Self::UdpSocket,
        buf: &'a mut [u8],
    ) -> impl Future<Output = io::Result<(usize, SocketAddr)>> + Send + 'a {
        TurmoilNet.udp_recv_from(socket, buf)
    }

    fn udp_local_addr(&self, socket: &Self::UdpSocket) -> io::Result<SocketAddr> {
        TurmoilNet.udp_local_addr(socket)
    }

    fn resolve(
        &self,
        host: String,
        port: u16,
    ) -> impl Future<Output = io::Result<Vec<SocketAddr>>> + Send {
        TurmoilNet.resolve(host, port)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// The pacers' cap before a round trip is known (`pace::FLOOR`), and the
    /// mark a writer refused at it waits for (less `pace::MIN_WRITE`).
    const FLOOR: u64 = 32 * 1024;
    const LOW: u64 = FLOOR - 8 * 1024;

    fn ms(t: u64) -> Time {
        sim_time(std::time::Duration::from_millis(t))
    }

    fn us(t: u64) -> Time {
        sim_time(std::time::Duration::from_micros(t))
    }

    /// A writer's waker, counting its wakes.
    #[derive(Default)]
    struct Wakes(AtomicUsize);

    impl std::task::Wake for Wakes {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    impl Wakes {
        fn count(&self) -> usize {
            self.0.load(Ordering::Relaxed)
        }
    }

    fn waker() -> (Arc<Wakes>, Waker) {
        let w = Arc::new(Wakes::default());
        (w.clone(), Waker::from(w))
    }

    type Log = Arc<Mutex<Vec<(u64, LinkEvent)>>>;

    /// A host's `n` paced channels of `profile`, each to a peer of its own
    /// and logging as link `i`, their logs' events in the order they came.
    fn channels(profile: &SctpProfile, n: u8) -> (SendBuffers, Vec<ConnKey>, Log) {
        let b = SendBuffers::new(SendBuffer {
            uplink_queue: std::time::Duration::from_millis(50),
            window: true,
        });
        let log: Log = Arc::default();
        let sink = {
            let log = log.clone();
            LinkSink(Arc::new(move |r: strims_node::event::LinkRecord| {
                log.lock().unwrap().push((r.link, r.event));
            }))
        };
        let keys = (0..n)
            .map(|i| {
                let local: SocketAddr =
                    format!("10.0.0.1:{}", 1000 + u16::from(i)).parse().unwrap();
                let peer: SocketAddr = format!("10.0.1.{}:2000", i + 1).parse().unwrap();
                let key = (local, peer);
                b.with(|x| {
                    x.conns.entry(key).or_default().log = Some((u64::from(i), sink.clone()));
                });
                b.open_channel(key, 1 << 20, profile);
                b.pace(key, profile);
                key
            })
            .collect();
        (b, keys, log)
    }

    /// The link's lows in the log, by the amounts they read.
    fn lows(log: &Log, link: u64) -> Vec<u64> {
        log.lock()
            .unwrap()
            .iter()
            .filter_map(|(l, e)| match e {
                LinkEvent::Low { buffered, .. } if *l == link => Some(*buffered),
                _ => None,
            })
            .collect()
    }

    /// The link's holds in the log.
    fn holds(log: &Log, link: u64) -> Vec<WriteWait> {
        log.lock()
            .unwrap()
            .iter()
            .filter_map(|(l, e)| match e {
                LinkEvent::Held(w) if *l == link => Some(*w),
                _ => None,
            })
            .collect()
    }

    /// A Chromium's stack is a Chromium's whatever its packet cost: its
    /// link setup and its host's kind (its timers' lateness, its pacer, the
    /// `hosts` table's) are Chromium's a nanosecond either side of the
    /// profile's 12 µs and at a testbed host's 11.7-13 µs, as at 12 µs.
    #[test]
    fn a_chromiums_stack_stays_a_chromiums_at_any_packet_cost() {
        use crate::late::HostKind;
        let own = SctpProfile::CHROMIUM.packet_cost.unwrap();
        let ns = Duration::from_nanos(1);
        for cost in [
            own - ns,
            own,
            own + ns,
            Duration::from_nanos(11_700),
            Duration::from_micros(13),
        ] {
            let p = SctpProfile {
                packet_cost: Some(cost),
                ..SctpProfile::CHROMIUM
            };
            let net = SimNet::new(None).with_rtc_stack(Some(p));
            assert_eq!(net.link_setup().name, LinkSetup::CHROMIUM.name, "{cost:?}");
            let mut s = crate::Scenario::new("t");
            s.hosts("v", 1, None);
            s.over_webrtc(&[Some(p)]);
            s.send_buffer = Some(SendBuffer {
                uplink_queue: std::time::Duration::from_millis(50),
                window: true,
            });
            assert_eq!(HostKind::of_host(&s, 0), HostKind::Chromium, "{cost:?}");
        }
    }

    /// A channel's setup goes past its writer's pacers, as a browser's
    /// stack sends its handshake past the page's: its flights go at once,
    /// whatever their bytes, and neither pacer counts them; once it is up
    /// its writer paces it, among its host's channels.
    #[test]
    fn a_channel_is_paced_from_its_setups_end() {
        for p in [SctpProfile::CHROMIUM, SctpProfile::FIREFOX] {
            let b = SendBuffers::new(SendBuffer {
                uplink_queue: std::time::Duration::from_millis(50),
                window: true,
            });
            let key: ConnKey = (
                "10.0.0.1:1000".parse().unwrap(),
                "10.0.1.1:2000".parse().unwrap(),
            );
            b.with(|x| {
                x.conns.entry(key).or_default();
            });
            b.open_channel(key, 1 << 20, &p);
            let (_, w) = waker();
            for _ in 0..4 {
                assert!(b.channel_write(&key, ms(0), &w) == Some(ChannelWrite::Go));
                b.wrote(&key, FLOOR as usize, true, ms(0), None);
            }
            b.with(|x| {
                assert!(x.conns[&key].pacer.is_none());
                assert!(
                    x.hosts
                        .get(&key.0.ip())
                        .is_none_or(|h| h.channels.is_empty())
                );
            });
            let _ = b.admit(key, 4 * FLOOR as usize, ms(0));
            let _ = b.acked(key, 4 * FLOOR as usize, ms(0));
            b.pace(key, &p);
            b.with(|x| {
                assert!(x.conns[&key].pacer.is_some());
                assert_eq!(x.conns[&key].shown, p.amount_at_sends.then_some(0));
                assert_eq!(x.hosts[&key.0.ip()].channels, [key]);
            });
            assert!(b.channel_write(&key, ms(1), &w) == Some(ChannelWrite::Go));
            b.wrote(&key, FLOOR as usize, true, ms(1), None);
            assert!(b.channel_write(&key, ms(1), &w) == Some(ChannelWrite::Wait));
        }
    }

    /// A writer refused at its own cap waits for the amount to fall to its
    /// mark, and wakes as it does.
    #[test]
    fn a_channels_writer_waits_for_its_own_mark() {
        let (b, k, log) = channels(&SctpProfile::FIREFOX, 1);
        let (wakes, w) = waker();
        assert!(b.channel_write(&k[0], ms(0), &w) == Some(ChannelWrite::Go));
        b.wrote(&k[0], FLOOR as usize, true, ms(0), None);
        assert!(b.channel_write(&k[0], ms(0), &w) == Some(ChannelWrite::Wait));
        assert_eq!(holds(&log, 0), [WriteWait::Channel]);
        assert!(b.admit(k[0], (FLOOR - LOW - 1) as usize, ms(1)).is_none());
        let woke = b.admit(k[0], 1, ms(2));
        woke.expect("at its mark").wake();
        assert_eq!(wakes.count(), 1);
        assert!(b.channel_write(&k[0], ms(2), &w) == Some(ChannelWrite::Go));
    }

    /// The channel's `bufferedamountlow` comes each time its amount falls
    /// to the threshold its writer last set from above, whether its writer
    /// waits or not, and never while it stays below: before a refusal, at
    /// half the channel's cap, as the browser sets it as it opens it.
    #[test]
    fn a_channels_low_comes_at_each_fall_to_its_threshold() {
        let (b, k, log) = channels(&SctpProfile::FIREFOX, 1);
        let (_, w) = waker();
        // The channels' cap is 1 MiB: half of it before a refusal. An
        // emptying below it fires nothing; a fall from above it does.
        let half: u64 = 1 << 19;
        b.channel_write(&k[0], ms(0), &w);
        b.wrote(&k[0], 1000, true, ms(0), None);
        b.admit(k[0], 1000, ms(1));
        assert_eq!(lows(&log, 0), Vec::<u64>::new());
        b.wrote(&k[0], half as usize + 1000, true, ms(1), None);
        b.admit(k[0], 999, ms(2));
        assert_eq!(lows(&log, 0), Vec::<u64>::new());
        b.admit(k[0], 1, ms(2));
        assert_eq!(lows(&log, 0), [half]);
        b.admit(k[0], half as usize, ms(3));
        assert_eq!(lows(&log, 0), [half]);
        // A refusal sets the threshold to its mark; the fall to it wakes
        // the writer.
        b.wrote(&k[0], FLOOR as usize, true, ms(3), None);
        assert!(b.channel_write(&k[0], ms(3), &w) == Some(ChannelWrite::Wait));
        assert!(b.admit(k[0], (FLOOR - LOW) as usize, ms(4)).is_some());
        assert_eq!(lows(&log, 0), [half, LOW]);
        // Below it, none; above it again and back, one more, though nothing
        // waits.
        b.admit(k[0], 1000, ms(5));
        assert!(b.channel_write(&k[0], ms(5), &w) == Some(ChannelWrite::Go));
        b.wrote(&k[0], 2000, true, ms(5), None);
        assert!(b.admit(k[0], 2000, ms(6)).is_none());
        assert_eq!(lows(&log, 0), [half, LOW, LOW - 1000]);
    }

    /// The host holds a channel's writer while the host's channels' load is
    /// at its cap (the floor, before a round trip), and frees it only at
    /// the writer's poll once the load is at its mark: neither another
    /// channel's fall nor its own wakes it, as nothing wakes a browser's
    /// writer asleep for its poll.
    #[test]
    fn a_host_holds_a_writer_until_its_poll() {
        let (b, k, log) = channels(&SctpProfile::FIREFOX, 2);
        let (wakes, w) = waker();
        assert!(b.channel_write(&k[1], ms(0), &w) == Some(ChannelWrite::Go));
        b.wrote(&k[1], 30_000, true, ms(0), None);
        assert!(b.channel_write(&k[0], ms(0), &w) == Some(ChannelWrite::Go));
        b.wrote(&k[0], 10_000, true, ms(0), None);
        assert!(b.channel_write(&k[0], ms(1), &w) == Some(ChannelWrite::Held));
        assert_eq!(holds(&log, 0), [WriteWait::Host]);
        assert_eq!(
            b.host_poll(&k[0], ms(6), &w),
            Some(ChannelWrite::Held),
            "over the host's mark"
        );
        // Channel 1's fall, then its own, bring the load to 15 kB, under
        // the mark.
        assert!(b.admit(k[1], 20_000, ms(7)).is_none());
        assert!(b.admit(k[0], 5_000, ms(8)).is_none());
        assert_eq!(wakes.count(), 0);
        assert_eq!(b.channel_write(&k[0], ms(9), &w), Some(ChannelWrite::Held));
        assert_eq!(b.host_poll(&k[0], ms(11), &w), Some(ChannelWrite::Go));
        assert_eq!(holds(&log, 0), [WriteWait::Host]);
    }

    /// Each writer the host holds polls on its own time and reads the
    /// host's load against its hold's mark: one at its mark goes without
    /// the host's admission, and its write holds another whose poll comes
    /// later, which waits on with no hold more.
    #[test]
    fn a_held_writer_reads_its_own_mark_at_its_own_poll() {
        let (b, k, log) = channels(&SctpProfile::FIREFOX, 3);
        let ((wakes0, w0), (wakes1, w1)) = (waker(), waker());
        assert_eq!(b.channel_write(&k[2], ms(0), &w0), Some(ChannelWrite::Go));
        b.wrote(&k[2], 40_000, true, ms(0), None);
        assert_eq!(b.channel_write(&k[0], ms(1), &w0), Some(ChannelWrite::Held));
        assert_eq!(b.channel_write(&k[1], ms(3), &w1), Some(ChannelWrite::Held));
        b.admit(k[2], 20_000, ms(4));
        // Channel 0's poll: the load, 20 kB, is at its mark.
        assert_eq!(b.host_poll(&k[0], ms(6), &w0), Some(ChannelWrite::Go));
        b.wrote(&k[0], 10_000, true, ms(6), None);
        assert_eq!((wakes0.count(), wakes1.count()), (0, 0));
        // Channel 1's, at 30 kB: over it.
        assert_eq!(b.host_poll(&k[1], ms(8), &w1), Some(ChannelWrite::Held));
        assert_eq!(holds(&log, 0), [WriteWait::Host]);
        assert_eq!(holds(&log, 1), [WriteWait::Host]);
    }

    /// A small write its host held at a cap of the floor goes once its
    /// host's cap has grown, though another channel of the host writes on at
    /// 1 MB/s with more buffered than the mark the floor gave.
    #[test]
    fn a_held_write_goes_once_its_hosts_cap_has_grown() {
        let (b, k, log) = channels(&SctpProfile::FIREFOX, 2);
        let ((_, small), (_, w)) = (waker(), waker());
        assert_eq!(b.channel_write(&k[1], ms(0), &w), Some(ChannelWrite::Go));
        b.wrote(&k[1], FLOOR as usize, true, ms(0), None);
        assert_eq!(
            b.channel_write(&k[0], ms(0), &small),
            Some(ChannelWrite::Held)
        );
        let mut went = None;
        for at in (5..2_000).step_by(5) {
            // The other channel's 10 kB each 10 ms, sent 30 to 40 ms on.
            if at % 10 == 0 {
                b.admit(k[1], 10_000, ms(at));
                let write = b.channel_write(&k[1], ms(at), &w);
                assert_eq!(write, Some(ChannelWrite::Go), "at {at} ms");
                b.wrote(&k[1], 10_000, true, ms(at), None);
            }
            assert!(b.buffered(k[1]).unwrap() > LOW, "at {at} ms");
            if b.host_poll(&k[0], ms(at), &small) == Some(ChannelWrite::Go) {
                b.wrote(&k[0], 24, true, ms(at), None);
                went = Some(at);
                break;
            }
        }
        assert!(went.is_some_and(|at| at < 400), "{went:?}");
        assert_eq!(holds(&log, 0), [WriteWait::Host]);
        assert_eq!(b.buffered(k[0]), Some(24));
    }

    /// The writers whose polls come at one instant take turns in the order
    /// their polls were armed: each once its host's channels were still
    /// over its last [`QUIET`] looks and the polls before it took theirs,
    /// so the first one's writes, and the second's poll, come before the
    /// next takes its turn.
    #[test]
    fn writers_due_at_one_instant_take_turns() {
        let (b, k, _) = channels(&SctpProfile::CHROMIUM, 3);
        let (_, w) = waker();
        let polls: Vec<u64> = k.iter().map(|c| b.arm_poll(c)).collect();
        assert_eq!(polls, [0, 1, 2]);
        let now = ms(5);
        // Their timers fire at once, the last armed polled first; none
        // takes its turn at its first look, nor before QUIET still looks.
        for i in [2, 1, 0] {
            assert!(!b.turn(&k[i], polls[i], now), "{i}: its first look");
        }
        for _ in 1..QUIET {
            for i in [2, 1, 0] {
                assert!(!b.turn(&k[i], polls[i], now));
            }
        }
        // At the QUIET-th still look, the first poll goes, though the others
        // looked first.
        assert!(!b.turn(&k[2], polls[2], now));
        assert!(!b.turn(&k[1], polls[1], now));
        assert!(b.turn(&k[0], polls[0], now));
        // It reads the load and writes: the others start counting again.
        assert_eq!(b.host_poll(&k[0], now, &w), Some(ChannelWrite::Go));
        b.wrote(&k[0], 4000, true, now, None);
        for _ in 0..QUIET {
            assert!(!b.turn(&k[2], polls[2], now));
            assert!(!b.turn(&k[1], polls[1], now));
        }
        assert!(!b.turn(&k[2], polls[2], now));
        assert!(b.turn(&k[1], polls[1], now));
        // Its check moves the host too.
        let _ = b.host_poll(&k[1], now, &w);
        for _ in 0..QUIET {
            assert!(!b.turn(&k[2], polls[2], now));
        }
        assert!(b.turn(&k[2], polls[2], now));
        b.with(|x| assert!(x.hosts[&k[0].0.ip()].due.is_empty()));
    }

    /// The polls a host arms for one deadline fire as late as one another,
    /// one draw of its stream; each new deadline takes the stream's next,
    /// so the deadlines' lateness is the stream's as drawn. Without a
    /// stream, or on a native host, polls are on time.
    #[test]
    fn polls_for_one_deadline_share_their_lateness() {
        use crate::late::{HostKind, Lateness, lateness};
        use strims_base::rng::det_rng;
        let pacer = PacerTimers::new(
            true,
            Some(Lateness::new(det_rng(8), HostKind::Firefox, false)),
            true,
            None,
            false,
            None,
            Duration::ZERO,
        );
        let mut fresh = det_rng(8);
        for d in 0..2000 {
            let want = lateness(&mut fresh, HostKind::Firefox, Source::Pacer, false);
            for _ in 0..3 {
                assert_eq!(pacer.draw(ms(5 + d)), want, "deadline {d}");
            }
        }
        // Deadlines armed in turn keep their draws: a poll for an earlier
        // deadline after one for a later draws nothing.
        let (a, b) = (pacer.draw(ms(9000)), pacer.draw(ms(9001)));
        assert_eq!(
            a,
            lateness(&mut fresh, HostKind::Firefox, Source::Pacer, false)
        );
        assert_eq!(
            b,
            lateness(&mut fresh, HostKind::Firefox, Source::Pacer, false)
        );
        assert_eq!(pacer.draw(ms(9000)), a);
        assert_eq!(pacer.draw(ms(9001)), b);
        let on_time = PacerTimers::new(true, None, true, None, false, None, Duration::ZERO);
        let native = PacerTimers::new(
            false,
            Some(Lateness::new(det_rng(8), HostKind::Native, false)),
            true,
            None,
            false,
            None,
            Duration::ZERO,
        );
        assert_eq!(on_time.draw(ms(5)), Duration::ZERO);
        assert_eq!(native.draw(ms(5)), Duration::ZERO);
        assert!(!native.turns);
    }

    /// A hold at the instant of its host's last frame write, or with the
    /// pass start a pass's write, starts as late past the write's due ms as
    /// the stream draws the hold start or the pass start, once for the
    /// instant, and no earlier than the instant; one at another instant, or
    /// with no frame write, at once; the next frame write's instant draws
    /// anew. With the pass start, a held write of the pass on a host without
    /// the probe draws its own hold start too, once for the pass; beside the
    /// probe it starts at the pass's start. A host with the timer probe
    /// draws the probe's model.
    #[test]
    fn a_frame_writers_holds_start_late() {
        use crate::late::{HostKind, Lateness, held_lateness, lateness, model};
        use strims_base::rng::det_rng;
        for (pass, source) in [(false, Source::Hold), (true, Source::Pass)] {
            for probe in [false, true] {
                let starts = HoldStarts::default();
                let pacer = PacerTimers::new(
                    true,
                    None,
                    true,
                    Some((
                        Lateness::new(det_rng(4), HostKind::Chromium, probe),
                        starts.clone(),
                    )),
                    pass,
                    None,
                    Duration::ZERO,
                );
                let mut fresh = det_rng(4);
                assert_eq!(pacer.hold_start(ms(0)), Duration::ZERO, "no frame write");
                let mut late = 0;
                for k in 0..400 {
                    // Every other write runs a ms past its due time.
                    let due = ms(250 * k);
                    let at = due + Duration::from_millis(i64::try_from(k % 2).unwrap());
                    starts.0.lock().unwrap().frame = Some((at, due));
                    let want = lateness(&mut fresh, HostKind::Chromium, source, probe);
                    let start = (due + want - at).max(Duration::ZERO);
                    for _ in 0..3 {
                        assert_eq!(pacer.hold_start(at), start, "frame {k}");
                    }
                    // With the pass start, a held write of the pass checked
                    // at its start draws its own hold start, once for the
                    // pass, from the same due ms, but beside the probe,
                    // where it starts there.
                    if pass {
                        assert_eq!(pacer.draws_held(), !probe);
                        let checked = at + start;
                        let held = held_lateness(&mut fresh, HostKind::Chromium, probe)
                            .map_or(Duration::ZERO, |hold| {
                                (due + hold - checked).max(Duration::ZERO)
                            });
                        for _ in 0..2 {
                            assert_eq!(pacer.held_start(at, checked), held, "frame {k}");
                        }
                        assert_eq!(
                            pacer.held_start(checked + Duration::from_millis(250), checked),
                            Duration::ZERO
                        );
                    }
                    assert_eq!(pacer.hold_start(at + Duration::MILLISECOND), Duration::ZERO);
                    late += u32::from(want > Duration::ZERO);
                }
                let m = model(HostKind::Chromium, source, probe);
                let want = 400 - 400 * m.shares[0] / 1000;
                assert!(
                    late.abs_diff(want) < 40,
                    "{source:?} {probe}: {late} of 400 drawn late, {want} the model's"
                );
            }
        }
        let starts = HoldStarts::default();
        let native = PacerTimers::new(
            false,
            None,
            true,
            Some((
                Lateness::new(det_rng(4), HostKind::Native, false),
                starts.clone(),
            )),
            true,
            None,
            Duration::ZERO,
        );
        starts.0.lock().unwrap().frame = Some((ms(5), ms(5)));
        assert_eq!(native.hold_start(ms(5)), Duration::ZERO);
        assert!(!native.pass, "a native host has no pass start");
    }

    /// A check that may begin a pass's hold keeps its link log events
    /// until it is decided: they go as they came where it isn't a hold that
    /// starts later, and after the write's begin at the hold's start where
    /// it is; a check made after hands its own at once.
    #[test]
    fn a_pass_holds_log_waits_for_its_start() {
        let (b, k, log) = channels(&SctpProfile::FIREFOX, 2);
        let (_, w) = waker();
        let events = |link: u64| -> Vec<String> {
            log.lock()
                .unwrap()
                .iter()
                .filter(|(l, _)| *l == link)
                .map(|(_, e)| format!("{e:?}"))
                .collect()
        };
        assert_eq!(b.channel_write(&k[1], ms(0), &w), Some(ChannelWrite::Go));
        b.wrote(&k[1], 40_000, true, ms(0), None);
        b.defer_log(&k[0]);
        assert_eq!(b.channel_write(&k[0], ms(0), &w), Some(ChannelWrite::Held));
        assert!(events(0).is_empty(), "{:?}", events(0));
        b.flush_log(&k[0], Some(4096));
        let got = events(0);
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got[0].starts_with("Began(4096)"), "{got:?}");
        assert!(got[1].starts_with("Checked"), "{got:?}");
        assert!(got[2].starts_with("Held(Host)"), "{got:?}");
        // Decided with no start, the events go as they came; and the log
        // records at once again after.
        b.defer_log(&k[1]);
        let _ = b.channel_write(&k[1], ms(1), &w);
        let before = events(1).len();
        b.flush_log(&k[1], None);
        assert!(events(1).len() > before);
        let _ = b.channel_write(&k[1], ms(2), &w);
        assert!(events(1).len() > before + 1, "{:?}", events(1));
        b.with(|x| assert!(x.conns.values().all(|c| c.deferred.is_none())));
    }

    /// With the pass start, a pass's write begun again at its start logs
    /// its begin then, before the check's events, which the log takes for
    /// the write's; only a node's paced channel is a pass's.
    #[test]
    fn a_pass_write_begins_again_at_its_start() {
        let (b, k, log) = channels(&SctpProfile::FIREFOX, 2);
        let (_, w) = waker();
        let events = |link: u64| -> Vec<String> {
            log.lock()
                .unwrap()
                .iter()
                .filter(|(l, _)| *l == link)
                .map(|(_, e)| format!("{e:?}"))
                .collect()
        };
        assert_eq!(b.channel_write(&k[1], ms(0), &w), Some(ChannelWrite::Go));
        b.wrote(&k[1], 40_000, true, ms(0), None);
        b.began(&k[0], 4096);
        assert_eq!(b.channel_write(&k[0], ms(1), &w), Some(ChannelWrite::Held));
        let got = events(0);
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got[0].starts_with("Began(4096)"), "{got:?}");
        assert!(got[1].starts_with("Checked"), "{got:?}");
        assert!(got[2].starts_with("Held(Host)"), "{got:?}");
        assert!(b.paced(&k[0]) && b.paced(&k[1]));
        let other: ConnKey = (
            "10.0.0.1:3000".parse().unwrap(),
            "10.0.2.1:2000".parse().unwrap(),
        );
        b.with(|x| x.conns.insert(other, Conn::default()));
        assert!(!b.paced(&other));
    }

    /// A page's sends at one instant begin one after another, each past
    /// the instant by the worker's time for those before it; a write it
    /// doesn't pace ends where it begins, and another instant starts again
    /// at its time.
    #[test]
    fn a_pages_sends_at_one_instant_take_its_workers_time() {
        let page = PageClock::default();
        let k: ConnKey = ("10.0.0.1:1".parse().unwrap(), "10.0.0.2:2".parse().unwrap());
        let at = ms(7);
        assert_eq!(page.at(at, false, 0), at, "nothing sent yet");
        assert_eq!(page.send(at, &k), at);
        assert_eq!(page.at(at, true, 0), at + PAGE_SEND_FIRST);
        let second = at + PAGE_SEND_FIRST + PAGE_GAP_FIRST;
        assert_eq!(page.at(at, false, 0), second);
        assert_eq!(page.send(at, &k), second);
        let third = second + PAGE_SEND + PAGE_GAP;
        assert_eq!(page.next(at, &k), third);
        assert_eq!(page.next(at, &k), third, "nothing sent");
        assert_eq!(page.send(at, &k), third);
        assert_eq!(page.at(at, true, 0), third + PAGE_SEND);
        // A write past its sends that the page doesn't pace.
        let unpaced = third + PAGE_SEND + PAGE_GAP;
        assert_eq!(page.at(at, false, 0), unpaced);
        assert_eq!(page.at(at, true, 0), unpaced, "ends where it began");
        // Another instant starts again at its time.
        assert_eq!(page.at(ms(8), false, 0), ms(8));
        assert_eq!(page.send(ms(8), &k), ms(8));
        assert_eq!(page.at(ms(8), true, 0), ms(8) + PAGE_SEND_FIRST);
    }

    /// A writer its stack's answer freed resumes past the answer, or past
    /// the page's work if the page was busy then, its sends and its link's
    /// records from there; the instant's other work follows it.
    #[test]
    fn a_pages_answer_frees_its_writer_within_the_step() {
        let page = PageClock::new(true, Duration::from_millis(1));
        let k: ConnKey = ("10.0.0.1:1".parse().unwrap(), "10.0.0.2:2".parse().unwrap());
        let o: ConnKey = ("10.0.0.1:3".parse().unwrap(), "10.0.0.3:2".parse().unwrap());
        let at = ms(7);
        assert_eq!(page.send(at, &o), at);
        page.held(at, &k);
        let free = at + PAGE_SEND_FIRST + PAGE_GAP_FIRST + PAGE_GAP;
        assert_eq!(
            page.take(at + Duration::from_micros(5)),
            (free, true),
            "busy"
        );
        assert_eq!(
            page.take(at + Duration::from_micros(400)),
            (at + Duration::from_micros(400), false),
            "idle"
        );
        let from = at + Duration::from_micros(400) + PAGE_ANSWER_IDLE;
        assert_eq!(page.resume(ms(8), k, Some(1), from), Some(from));
        assert_eq!(page.at(ms(8), false, 1), from);
        assert_eq!(page.send(ms(8), &k), from);
        assert_eq!(page.at(ms(8), true, 1), from + PAGE_SEND);
        assert_eq!(page.next(ms(8), &k), from + PAGE_SEND + PAGE_GAP);
        // The instant's other work starts at it.
        assert_eq!(page.at(ms(8), false, 2), ms(8));
        assert_eq!(page.send(ms(8), &o), ms(8));
        // A resume never reads earlier than the page's last work, and one
        // a step or more past its task never comes.
        let free = ms(8) + PAGE_SEND_FIRST + PAGE_GAP_FIRST;
        let late = at + Duration::from_micros(1);
        assert_eq!(page.resume(ms(8), k, Some(1), late), Some(free));
        assert_eq!(page.resume(ms(8), k, Some(1), at), None);
    }

    /// The instant's ordinary work around a freed writer's goes past it:
    /// a send after the writer's begins once the writer's work ends, never
    /// beside it on the one worker.
    #[test]
    fn a_pages_work_at_an_instant_goes_past_its_freed_writers() {
        let page = PageClock::new(true, Duration::from_millis(1));
        let k: ConnKey = ("10.0.0.1:1".parse().unwrap(), "10.0.0.2:2".parse().unwrap());
        let o: ConnKey = ("10.0.0.1:3".parse().unwrap(), "10.0.0.3:2".parse().unwrap());
        let at = ms(8);
        assert_eq!(page.send(at, &o), at);
        let free = at + PAGE_SEND_FIRST + PAGE_GAP_FIRST;
        // The writer's task came within the step; the page was busy.
        assert_eq!(
            page.resume(at, k, Some(1), at - Duration::from_micros(100)),
            Some(free)
        );
        assert_eq!(page.send(at, &k), free);
        let past = free + PAGE_SEND + PAGE_GAP;
        assert_eq!(page.next(at, &o), past);
        assert_eq!(page.at(at, false, 2), past);
        assert_eq!(page.send(at, &o), past);
        assert_eq!(page.at(at, true, 2), past + PAGE_SEND);
        assert_eq!(page.next(at, &o), past + PAGE_SEND + PAGE_GAP);
    }

    /// The page takes two answers that come in one step first in, first
    /// out: the second once the writer the first freed has sent.
    #[test]
    fn a_pages_answers_go_first_in_first_out() {
        let page = PageClock::new(true, Duration::from_millis(1));
        let at = ms(7);
        let first = at + Duration::from_micros(100);
        assert_eq!(page.take(first), (first, false));
        page.freed(first + PAGE_ANSWER_IDLE);
        let sent = first + PAGE_ANSWER_IDLE + PAGE_SEND;
        assert_eq!(page.take(first + Duration::from_micros(2)), (sent, true));
        assert_eq!(
            page.take(at + Duration::from_micros(300)),
            (at + Duration::from_micros(300), false)
        );
    }

    /// A due writer that stops looking holds the others back only a few
    /// rounds, and none past its instant: the next instant's writers find
    /// it gone.
    #[test]
    fn a_due_writer_gone_holds_no_turns() {
        let (b, k, _) = channels(&SctpProfile::FIREFOX, 2);
        let polls: Vec<u64> = k.iter().map(|c| b.arm_poll(c)).collect();
        assert!(!b.turn(&k[0], polls[0], ms(5)));
        // Its task goes; the other's looks pass it after a few rounds.
        let looks = (0..100)
            .position(|_| b.turn(&k[1], polls[1], ms(5)))
            .expect("past the gone writer");
        assert!(looks < 4 * QUIET as usize, "{looks}");
        assert_eq!(b.evicted(), 1);
        // One that came at an instant before holds none at the next, though
        // its poll came first.
        assert!(!b.turn(&k[0], polls[0], ms(9)));
        let poll = b.arm_poll(&k[1]);
        for _ in 0..QUIET {
            assert!(!b.turn(&k[1], poll, ms(10)));
        }
        b.with(|x| {
            let due = &x.hosts[&k[0].0.ip()].due;
            assert!(due.iter().all(|d| d.at == ms(10)), "{due:?}");
        });
        assert!(b.turn(&k[1], poll, ms(10)));
    }

    /// A Chromium page counts its channel's amount itself: each message on
    /// its last reading, less what each of the stack's answers says it sent,
    /// and nothing as the stack sends between.
    #[test]
    fn a_chromium_page_counts_its_channels_amount() {
        let (b, k, _) = channels(&SctpProfile::CHROMIUM, 1);
        let read = || b.buffered(k[0]).unwrap();
        b.wrote(&k[0], 1000, true, us(0), None);
        b.wrote(&k[0], 500, true, us(100), None);
        assert_eq!(read(), 1500);
        // The stack sends the first message: the page reads it only at the
        // stack's answer.
        b.admit(k[0], 1000, us(150));
        assert_eq!(read(), 1500);
        b.answered(k[0], 1000, us(160));
        assert_eq!(read(), 500);
        // Past the answer the reading holds as the stack sends ...
        b.wrote(&k[0], 2000, true, ms(2), None);
        b.admit(k[0], 1000, ms(5));
        assert_eq!(read(), 2500);
        // ... and the next message adds to it, not to the stack's 1500.
        b.wrote(&k[0], 300, true, ms(6), None);
        assert_eq!(read(), 2800);
        // The answer takes off what the stack had sent by then: a message
        // the page wrote after stays on its count, though the stack sent
        // it before the page took the answer.
        b.admit(k[0], 1500, ms(9));
        b.wrote(&k[0], 700, true, ms(9), None);
        b.admit(k[0], 1000, ms(9));
        assert_eq!(read(), 3500);
        b.answered(k[0], 2800, ms(9));
        assert_eq!(read(), 700);
    }

    /// A Chromium writer refused at its cap waits however much its stack
    /// sends, and wakes on the stack's first answer that brings its reading
    /// to its mark; Firefox's reads its stack's amount and goes at its mark.
    #[test]
    fn a_chromium_writer_wakes_on_its_stacks_answer() {
        let (b, k, log) = channels(&SctpProfile::CHROMIUM, 1);
        let (_, w) = waker();
        b.wrote(&k[0], FLOOR as usize, true, ms(0), None);
        assert!(b.channel_write(&k[0], ms(0), &w) == Some(ChannelWrite::Wait));
        assert!(b.admit(k[0], 4000, us(100)).is_none());
        // An answer over the mark wakes nothing.
        assert!(b.answered(k[0], 4000, us(200)).is_none());
        assert_eq!(b.buffered(k[0]), Some(FLOOR - 4000));
        assert!(b.admit(k[0], (FLOOR - 4000 - 1) as usize, ms(10)).is_none());
        assert_eq!(b.buffered(k[0]), Some(FLOOR - 4000));
        assert!(
            b.answered(k[0], (FLOOR - 4000 - 1) as usize, ms(10))
                .is_some(),
            "at its mark"
        );
        assert_eq!(lows(&log, 0), [1]);

        let (b, k, _) = channels(&SctpProfile::FIREFOX, 1);
        b.wrote(&k[0], FLOOR as usize, true, ms(0), None);
        assert!(b.channel_write(&k[0], ms(0), &w) == Some(ChannelWrite::Wait));
        assert!(b.admit(k[0], 4000, us(500)).is_none());
        assert!(
            b.admit(k[0], (FLOOR - LOW - 4000) as usize, ms(10))
                .is_some()
        );
    }
}
