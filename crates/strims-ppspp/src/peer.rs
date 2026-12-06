// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A peer's runner state: its channel ids, transfer metrics, upload weight,
//! link reading and the PUSH_READs it sent.

use std::collections::{BTreeMap, VecDeque};

use strims_base::path::PathReading;
use strims_base::stats::Sma;
use strims_base::time::{Duration, Time};

use crate::push_read::{PushReadReport, REPORTS_PER_PEER};
use crate::runner::SwarmKey;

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

/// A peer's runner state.
#[derive(Debug)]
pub(crate) struct RunnerPeer {
    pub(crate) id: Vec<u8>,
    /// Our channel ids on this peer's frames. Bound: one per swarm.
    pub(crate) channels: BTreeMap<u64, SwarmKey>,
    pub(crate) read: TransferMetrics,
    pub(crate) write: TransferMetrics,
    /// Data bytes that verified and were new to us: what upload weights
    /// may reward, so a peer can't earn upload with junk or duplicates.
    /// `read` counts every data byte.
    pub(crate) useful: TransferMetrics,
    pub(crate) qos_weight: Option<u64>,
    /// The driver's measure of the link's path.
    pub(crate) link_path: Option<PathReading>,
    /// Since when data has been queued for it without a break; nil while
    /// none is (hybrid only).
    pub(crate) queued_since: Time,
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
            read: TransferMetrics::new(now),
            write: TransferMetrics::new(now),
            useful: TransferMetrics::new(now),
            qos_weight: None,
            link_path: None,
            queued_since: Time::NIL,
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
}
