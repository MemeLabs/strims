// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A peer's write queues, wake state and transfer metrics.
//!
//! The driver pulls frames with
//! [`Runner::poll_transmit`](crate::Runner::poll_transmit) while
//! [`Runner::wants_transmit`](crate::Runner::wants_transmit) is true: a
//! write cycle. [`Wake`] says when the next cycle starts. `enqueue` defers
//! it to the next tick of the runner's clock, `enqueue_now` starts it at
//! once (and queues [`Event::Transmit`](crate::Event::Transmit)), and
//! `push_data` doesn't start one.
//!
//! Bounds: the task queue holds each of the peer's channels at most once,
//! and each data queue at most
//! [`DATA_QUEUE_CAP`](crate::DATA_QUEUE_CAP) live entries, a channel's
//! answers at most a window of them (the scheduler's `handle_request`);
//! refused entries are counted in [`PeerStats::dropped`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use strims_base::path::PathReading;
use strims_base::stats::Sma;
use strims_base::time::{Duration, Time};
use strims_binmap::Bin;

use crate::peer_data_queue::PeerDataQueue;
use crate::peer_writer_queue::PeerTaskRunnerQueue;
use crate::push_read::{PushReadReport, REPORTS_PER_PEER};
use crate::runner::{PeerKey, SwarmKey};
use crate::scheduler::{PeerPriority, PeerTaskQueue};

/// When a peer writes next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    /// No write cycle pending.
    Idle,
    /// Start a write cycle at the next tick.
    AtTick,
    /// In a write cycle: the driver polls frames.
    Now,
    /// Start a write cycle then, for HAVEs held
    /// ([`crate::scheduler_peer::HAVE_HOLD`]).
    At(Time),
}

/// Bytes and their rate over a minute.
#[derive(Clone, Debug)]
pub(crate) struct TransferMetrics {
    count: u64,
    rate: Sma,
}

impl TransferMetrics {
    pub(crate) fn new(now: Time) -> TransferMetrics {
        TransferMetrics {
            count: 0,
            rate: Sma::new(60, Duration::SECOND, now),
        }
    }

    /// Counts `n` bytes.
    pub(crate) fn add(&mut self, n: u64, now: Time) {
        if n == 0 {
            return;
        }
        self.count = self.count.saturating_add(n);
        self.rate.add(n, now);
    }

    /// Bytes counted in all.
    pub(crate) fn count(&self) -> u64 {
        self.count
    }

    /// Bytes per second over the window.
    pub(crate) fn rate(&mut self, now: Time) -> u64 {
        self.rate.rate(Duration::SECOND, now)
    }

    pub(crate) fn snapshot(&mut self, now: Time) -> TransferMetricsSnapshot {
        TransferMetricsSnapshot {
            count: self.count,
            rate: self.rate(now),
        }
    }
}

/// Data bytes in total, and bytes per second over the last minute.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransferMetricsSnapshot {
    pub count: u64,
    pub rate: u64,
}

/// Data received from and sent to a peer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MetricsSnapshot {
    pub read: TransferMetricsSnapshot,
    pub write: TransferMetricsSnapshot,
}

/// A peer's transfer totals, and per swarm.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PeerMetricsSnapshot {
    pub metrics: MetricsSnapshot,
    pub swarms: Vec<(SwarmKey, MetricsSnapshot)>,
}

/// A peer's queue state, for diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerStats {
    pub wants_transmit: bool,
    /// Channels queued to write.
    pub queued_channels: bool,
    /// Live entries per priority (pushes, then answers).
    pub queued_data: [usize; 2],
    /// Ring entries per priority, live or dead.
    pub queue_ring: [usize; 2],
    /// Requests and pushes refused because a queue, or a channel's window
    /// of answers, was full.
    pub dropped: u64,
    /// The driver's measure of the link's path ([`Runner::set_peer_path`]).
    ///
    /// [`Runner::set_peer_path`]: crate::Runner::set_peer_path
    pub path: Option<PathReading>,
}

/// A peer's runner state.
#[derive(Debug)]
pub(crate) struct RunnerPeer {
    pub(crate) id: Vec<u8>,
    /// Our channel ids on this peer's frames. Bound: one per swarm.
    pub(crate) channels: BTreeMap<u64, SwarmKey>,
    /// Channels with messages to write. Bound: one entry per channel.
    pub(crate) rq: PeerTaskRunnerQueue<SwarmKey>,
    /// Data to send, by [`PeerPriority`].
    pub(crate) dq: [PeerDataQueue<SwarmKey>; 3],
    pub(crate) wake: Wake,
    pub(crate) read: TransferMetrics,
    pub(crate) write: TransferMetrics,
    /// Data bytes that verified and were new to us: what the upload
    /// weights reward, so a peer can't earn upload with junk or
    /// duplicates. `read` counts every data byte.
    pub(crate) useful: TransferMetrics,
    pub(crate) qos_weight: Option<u64>,
    pub(crate) dropped: u64,
    /// The driver's measure of the link's path.
    pub(crate) link_path: Option<PathReading>,
    /// When a push was last queued for it; nil before the first.
    pub(crate) pushed: Time,
    /// Since when data has been queued for it without a break; nil while
    /// none is (hybrid only).
    pub(crate) queued_since: Time,
    /// Hybrid answers written to it, in bytes, over the last second.
    pub(crate) answered: Sma,
    /// The PUSH_READs taken from it that the driver hasn't. Bound:
    /// [`REPORTS_PER_PEER`].
    pub(crate) push_reads: VecDeque<PushReadReport>,
    /// When its link last told something an uplink meter reads: the driver
    /// read what its transport holds unsent, or a PUSH_READ was taken from it.
    /// Nil before.
    pub(crate) sensed: Time,
}

impl RunnerPeer {
    pub(crate) fn new(id: &[u8], now: Time) -> RunnerPeer {
        RunnerPeer {
            id: id.to_vec(),
            channels: BTreeMap::new(),
            rq: PeerTaskRunnerQueue::default(),
            dq: Default::default(),
            wake: Wake::Idle,
            read: TransferMetrics::new(now),
            write: TransferMetrics::new(now),
            useful: TransferMetrics::new(now),
            qos_weight: None,
            dropped: 0,
            link_path: None,
            pushed: Time::NIL,
            queued_since: Time::NIL,
            answered: Sma::new(10, Duration::from_millis(100), now),
            push_reads: VecDeque::new(),
            sensed: Time::NIL,
        }
    }

    /// Keeps `r` for the driver, over the oldest kept.
    pub(crate) fn keep_push_read(&mut self, r: PushReadReport) {
        self.sensed = r.at;
        if self.push_reads.len() >= REPORTS_PER_PEER {
            self.push_reads.pop_front();
        }
        self.push_reads.push_back(r);
    }

    /// The data queue for `pri`.
    pub(crate) fn queue(&self, pri: PeerPriority) -> &PeerDataQueue<SwarmKey> {
        let [high, low, scavenger] = &self.dq;
        match pri {
            PeerPriority::High => high,
            PeerPriority::Low => low,
            PeerPriority::Scavenger => scavenger,
        }
    }

    pub(crate) fn queue_mut(&mut self, pri: PeerPriority) -> &mut PeerDataQueue<SwarmKey> {
        let [high, low, scavenger] = &mut self.dq;
        match pri {
            PeerPriority::High => high,
            PeerPriority::Low => low,
            PeerPriority::Scavenger => scavenger,
        }
    }

    /// True if nothing is queued.
    pub(crate) fn is_idle(&self) -> bool {
        self.rq.is_empty() && self.dq.iter().all(|q| q.is_empty())
    }

    pub(crate) fn stats(&self) -> PeerStats {
        PeerStats {
            wants_transmit: self.wake == Wake::Now,
            queued_channels: !self.rq.is_empty(),
            queued_data: [self.dq[0].len(), self.dq[1].len() + self.dq[2].len()],
            queue_ring: [
                self.dq[0].ring_len(),
                self.dq[1].ring_len() + self.dq[2].ring_len(),
            ],
            dropped: self.dropped,
            path: self.link_path,
        }
    }
}

/// The peers as the scheduler sees them. `transmit` collects peers that
/// started a write cycle, for [`Event::Transmit`](crate::Event::Transmit).
pub(crate) struct Queues<'a> {
    pub(crate) peers: &'a mut slotmap::SlotMap<PeerKey, RunnerPeer>,
    pub(crate) transmit: &'a mut BTreeSet<PeerKey>,
}

impl PeerTaskQueue for Queues<'_> {
    fn enqueue(&mut self, peer: PeerKey, swarm: SwarmKey) {
        if let Some(p) = self.peers.get_mut(peer)
            && p.rq.push(swarm)
            && p.wake == Wake::Idle
        {
            p.wake = Wake::AtTick;
        }
    }

    fn enqueue_now(&mut self, peer: PeerKey, swarm: SwarmKey) {
        if let Some(p) = self.peers.get_mut(peer) {
            p.rq.push(swarm);
            if p.wake != Wake::Now {
                p.wake = Wake::Now;
                self.transmit.insert(peer);
            }
        }
    }

    fn push_data(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
    ) -> bool {
        let Some(p) = self.peers.get_mut(peer) else {
            return true;
        };
        if pri == PeerPriority::High {
            p.pushed = t;
        }
        if let Some(q) = p.dq.get_mut(pri.index())
            && !q.push(swarm, b, t)
        {
            p.dropped = p.dropped.saturating_add(1);
            return false;
        }
        true
    }

    fn push_answer(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
        cap: usize,
    ) -> bool {
        let Some(p) = self.peers.get_mut(peer) else {
            return true;
        };
        if !p.queue_mut(pri).push_capped(swarm, b, t, cap) {
            p.dropped = p.dropped.saturating_add(1);
            return false;
        }
        true
    }

    fn covers_data(&self, peer: PeerKey, swarm: SwarmKey, b: Bin, pri: PeerPriority) -> bool {
        self.peers
            .get(peer)
            .is_some_and(|p| p.queue(pri).covers(swarm, b))
    }

    fn data_time(&self, peer: PeerKey, swarm: SwarmKey, b: Bin, pri: PeerPriority) -> Option<Time> {
        self.peers.get(peer)?.queue(pri).time_of(swarm, b)
    }

    fn remove_data_before(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        from: Bin,
        pri: PeerPriority,
        f: impl FnMut(Bin, u32, Time),
    ) {
        if let Some(p) = self.peers.get_mut(peer) {
            p.queue_mut(pri).remove_before(swarm, from, f);
        }
    }

    fn push_front_data(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
    ) {
        if let Some(q) = self
            .peers
            .get_mut(peer)
            .and_then(|p| p.dq.get_mut(pri.index()))
        {
            q.push_front(swarm, b, t);
        }
    }

    fn remove_data(&mut self, peer: PeerKey, swarm: SwarmKey, b: Bin, pri: PeerPriority) {
        if let Some(q) = self
            .peers
            .get_mut(peer)
            .and_then(|p| p.dq.get_mut(pri.index()))
        {
            q.remove(swarm, b);
        }
    }

    fn remove_runner(&mut self, peer: PeerKey, swarm: SwarmKey) {
        if let Some(p) = self.peers.get_mut(peer) {
            p.rq.remove(swarm);
            for q in &mut p.dq {
                q.remove_all(swarm);
            }
        }
    }
}
