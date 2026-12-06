// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The interface between the [peer scheduler](crate::swarm_controller::legacy::scheduler_peer) and
//! the peers' write queues.
//!
//! The scheduler sees a peer through [`PeerTaskQueue`], a trait so the
//! scheduler can be tested against a mock. A channel is named by its peer
//! and its swarm: a peer runs at most one channel per swarm.

use strims_base::time::Time;
use strims_binmap::Bin;

use crate::codec::Stream;
use crate::runner::{PeerKey, SwarmKey};

/// The data queue an entry goes to. A peer's write cycle drains them in
/// order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PeerPriority {
    /// Pushes to stream subscribers.
    High = 0,
    /// Answers to requests, in swarms that don't push.
    Low = 1,
    /// Answers to requests in [`PushMode::Hybrid`](crate::PushMode::Hybrid)
    /// swarms, which go only while no push waits
    /// ([`crate::swarm_controller::legacy::answer_gate`]).
    Scavenger = 2,
}

impl PeerPriority {
    pub(crate) const ALL: [PeerPriority; 3] = [
        PeerPriority::High,
        PeerPriority::Low,
        PeerPriority::Scavenger,
    ];

    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

/// What a channel scheduler asks of its peer; the channel is
/// `(peer, swarm)`.
pub(crate) trait PeerTaskQueue {
    /// Queues the channel's task runner (`Write`) for the next write cycle,
    /// which starts at the next tick if the peer is idle.
    fn enqueue(&mut self, peer: PeerKey, swarm: SwarmKey);
    /// Queues the channel's task runner and starts a write cycle now.
    fn enqueue_now(&mut self, peer: PeerKey, swarm: SwarmKey);
    /// Queues a bin to send. Doesn't start a write cycle: the caller
    /// enqueues the channel when the bin should go out. A full queue
    /// refuses the bin: false.
    fn push_data(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
    ) -> bool;
    /// Queues the answer to a request for `b` that arrived at `t`, as
    /// `push_data` does, unless the channel has `cap` entries at `pri`: a
    /// refused answer is false.
    fn push_answer(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
        cap: usize,
    ) -> bool;
    /// Whether the channel's entries at `pri` cover every chunk of `b`.
    fn covers_data(&self, peer: PeerKey, swarm: SwarmKey, b: Bin, pri: PeerPriority) -> bool;
    /// The time the channel's entry for exactly `b` at `pri` carries (of
    /// several, the one queued while it had none), if it has one.
    fn data_time(&self, peer: PeerKey, swarm: SwarmKey, b: Bin, pri: PeerPriority) -> Option<Time>;
    /// Drops the channel's entries at `pri` for the bins numbered before
    /// `from` (each starts before it), passing each bin, its entries and
    /// the time of the first to `f`.
    fn remove_data_before(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        from: Bin,
        pri: PeerPriority,
        f: impl FnMut(Bin, u32, Time),
    );
    /// Puts a bin back at the front.
    fn push_front_data(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
    );
    /// Drops queued bins inside `b`.
    fn remove_data(&mut self, peer: PeerKey, swarm: SwarmKey, b: Bin, pri: PeerPriority);
    /// Drops everything the channel queued.
    fn remove_runner(&mut self, peer: PeerKey, swarm: SwarmKey);
}

/// The first bin of stream `s`: chunk `s`.
pub(crate) fn stream_bin_offset(s: Stream) -> Bin {
    Bin(u64::from(s) * 2)
}
