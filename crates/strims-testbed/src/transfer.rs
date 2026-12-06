// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Who serves whom in one swarm: a node's transfers at one sample.

use strims_node_core::{HostId, NodeMetrics, SwarmControllerKind, SwarmKey};
use strims_ppspp::ChannelSchedulerStats;

/// A node's transfers in one swarm at one sample, as its runner counts
/// them: cumulative, so they restart at zero with the swarm's scheduler or
/// a peer's channel. The testbed's nodes log one each second, and
/// strims-sim's `calibration_star` the same, so who serves whom in a real
/// swarm compares line for line with the simulated one.
///
/// The fields that are the legacy controller's counters (its scheduler's
/// and push stats, ppspp `SwarmSchedulerStats` and `PushStats`, and a
/// peer's queues and request window) are `None` under another controller
/// ([`RunnerMetrics::controller`](strims_node_core::RunnerMetrics::controller)),
/// which keeps none of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransferSample {
    /// Chunks written to peers, and of them pushes to subscribers.
    pub chunks_sent: Option<u64>,
    pub pushed_chunks: Option<u64>,
    /// Subscriptions served, and the streams with an open parent.
    pub children: Option<usize>,
    pub parents: Option<usize>,
    /// Per stream, its open parent's index, as the caller maps host ids
    /// (`None` inside: no parent, or one it can't map).
    pub parent_peers: Option<Vec<Option<usize>>>,
    /// As a child: pushes before their deadline, deadlines released to
    /// pull, and pushes after their release.
    pub hits: Option<u64>,
    pub misses: Option<u64>,
    pub late: Option<u64>,
    /// As a child: subscriptions opened, declined, unanswered, closed by
    /// their parent, cancelled for misses, and replaced by a faster peer.
    pub opens: Option<u64>,
    pub declined: Option<u64>,
    pub open_timeouts: Option<u64>,
    pub shed: Option<u64>,
    pub pruned: Option<u64>,
    pub switched: Option<u64>,
    /// As a parent: subscriptions accepted and declined, subscribers
    /// closed for a saturated uplink, and pushes dropped as stale.
    pub accepted: Option<u64>,
    pub rejected: Option<u64>,
    pub sheds_sent: Option<u64>,
    pub stale_drops: Option<u64>,
    /// Per stream with an open parent, the parent's mean push delay and
    /// the deadline it gets, in milliseconds.
    pub parent_lag: Option<Vec<Option<(u64, u64)>>>,
    /// Each peer running the swarm, in link order.
    pub peers: Vec<PeerTransfer>,
    /// The bytes the node wrote to its links that weren't chunk data, every
    /// swarm's and port's: its driver's bytes written less its runner's data
    /// bytes sent. The transports' framing isn't in them. The runner counts
    /// data as it frames it and the driver as it writes it, so while its
    /// links hold a backlog this reads low.
    pub overhead: u64,
}

/// One peer's channel in a [`TransferSample`]. Its queues and request
/// window are the legacy controller's: `None` under another, and under it
/// zeros while it keeps none for the peer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerTransfer {
    /// The peer's index, as the caller maps host ids (`None`: unknown).
    pub peer: Option<usize>,
    /// Data bytes written to it and read from it.
    pub sent: u64,
    pub received: u64,
    /// REQUEST messages it sent us, and we sent it.
    pub requests_in: u64,
    pub requests_out: u64,
    /// Its data queues (all swarms): pushes, then request answers.
    pub queued: Option<[usize; 2]>,
    /// Our request window toward it: the cap and the bytes requested and
    /// not yet received, the round trip the window reads and the request
    /// timeout (ms), and the request deadlines outstanding.
    pub cwnd: Option<i64>,
    pub flight: Option<i64>,
    pub rtt_ms: Option<u64>,
    pub cto_ms: Option<u64>,
    pub pending: Option<usize>,
}

impl TransferSample {
    /// `swarm`'s transfers in `m`: under the legacy controller while the
    /// swarm has its scheduler, under another while the swarm has
    /// channels, its legacy fields `None`; `None` otherwise.
    pub fn of(
        m: &NodeMetrics,
        swarm: SwarmKey,
        index_of: impl Fn(&HostId) -> Option<usize>,
    ) -> Option<TransferSample> {
        let sw = m.runner.swarms.iter().find(|s| s.swarm == swarm)?;
        let legacy = m.runner.controller == SwarmControllerKind::LEGACY;
        let (sched, push) = match (sw.scheduler, sw.push.as_ref()) {
            (Some(sched), Some(push)) => (Some(sched), Some(push)),
            _ if legacy || sw.channels == 0 => return None,
            _ => (None, None),
        };
        let peers = m
            .runner
            .peers
            .iter()
            .filter_map(|p| {
                let ch = p.channels.iter().find(|c| c.swarm == swarm)?;
                let (requests_in, requests_out) = ch
                    .stats
                    .map_or((0, 0), |s| (s.inbound.request, s.outbound.request));
                // The legacy controller's, zero while it keeps none.
                let w = |f: fn(&ChannelSchedulerStats) -> i64| {
                    legacy.then(|| ch.scheduler.as_ref().map_or(0, f))
                };
                Some(PeerTransfer {
                    peer: index_of(&p.host_id),
                    sent: ch.metrics.write.count,
                    received: ch.metrics.read.count,
                    requests_in,
                    requests_out,
                    queued: legacy.then(|| p.queues.map_or([0, 0], |q| q.queued_data)),
                    cwnd: w(|w| w.cwnd),
                    flight: w(|w| w.flight_size),
                    rtt_ms: w(|w| w.rtt_mean.as_millis()).map(|x| x as u64),
                    cto_ms: w(|w| w.cto.as_millis()).map(|x| x as u64),
                    pending: w(|w| w.pending_requests as i64).map(|x| x as usize),
                })
            })
            .collect();
        Some(TransferSample {
            chunks_sent: sched.map(|s| s.chunks_sent),
            pushed_chunks: sched.map(|s| s.pushed_chunks),
            children: push.map(|p| p.children),
            parents: push.map(|p| p.parents.iter().filter(|p| p.is_some()).count()),
            parent_peers: push.map(|_| {
                sw.parent_hosts
                    .iter()
                    .map(|h| h.as_ref().and_then(&index_of))
                    .collect()
            }),
            hits: push.map(|p| p.hits),
            misses: push.map(|p| p.misses),
            late: push.map(|p| p.late),
            opens: push.map(|p| p.opens),
            declined: push.map(|p| p.declined),
            open_timeouts: push.map(|p| p.open_timeouts),
            shed: push.map(|p| p.shed),
            pruned: push.map(|p| p.pruned),
            switched: push.map(|p| p.switched),
            accepted: push.map(|p| p.accepted),
            rejected: push.map(|p| p.rejected),
            sheds_sent: push.map(|p| p.sheds_sent),
            stale_drops: push.map(|p| p.stale_drops),
            parent_lag: push.map(|p| {
                p.parent_lag
                    .iter()
                    .map(|l| l.map(|(d, dl)| (d.as_millis() as u64, dl.as_millis() as u64)))
                    .collect()
            }),
            peers,
            overhead: m
                .driver
                .bytes_written
                .saturating_sub(m.runner.totals.outbound.data_bytes),
        })
    }

    /// One JSON object, fields named as here, a `None` as `null`.
    pub fn json(&self) -> String {
        let peers: Vec<String> = self
            .peers
            .iter()
            .map(|p| {
                format!(
                    "{{\"peer\":{},\"sent\":{},\"received\":{},\"requests_in\":{},\"requests_out\":{},\"queued\":{},\"cwnd\":{},\"flight\":{},\"rtt_ms\":{},\"cto_ms\":{},\"pending\":{}}}",
                    opt(p.peer),
                    p.sent,
                    p.received,
                    p.requests_in,
                    p.requests_out,
                    p.queued
                        .map_or("null".to_owned(), |q| format!("[{},{}]", q[0], q[1])),
                    opt(p.cwnd),
                    opt(p.flight),
                    opt(p.rtt_ms),
                    opt(p.cto_ms),
                    opt(p.pending),
                )
            })
            .collect();
        let parents = self.parent_peers.as_ref().map_or("null".to_owned(), |v| {
            let v: Vec<String> = v.iter().map(|p| opt(*p)).collect();
            format!("[{}]", v.join(","))
        });
        let lag = self.parent_lag.as_ref().map_or("null".to_owned(), |v| {
            let v: Vec<String> = v
                .iter()
                .map(|l| l.map_or("null".to_owned(), |(d, dl)| format!("[{d},{dl}]")))
                .collect();
            format!("[{}]", v.join(","))
        });
        format!(
            "{{\"chunks_sent\":{},\"pushed_chunks\":{},\"children\":{},\"parents\":{},\"hits\":{},\"misses\":{},\"late\":{},\"opens\":{},\"declined\":{},\"open_timeouts\":{},\"shed\":{},\"pruned\":{},\"switched\":{},\"accepted\":{},\"rejected\":{},\"sheds_sent\":{},\"stale_drops\":{},\"overhead\":{},\"parent_peers\":{parents},\"parent_lag\":{lag},\"peers\":[{}]}}",
            opt(self.chunks_sent),
            opt(self.pushed_chunks),
            opt(self.children),
            opt(self.parents),
            opt(self.hits),
            opt(self.misses),
            opt(self.late),
            opt(self.opens),
            opt(self.declined),
            opt(self.open_timeouts),
            opt(self.shed),
            opt(self.pruned),
            opt(self.switched),
            opt(self.accepted),
            opt(self.rejected),
            opt(self.sheds_sent),
            opt(self.stale_drops),
            self.overhead,
            peers.join(","),
        )
    }
}

/// `v`'s JSON: its number, or `null`.
fn opt(v: Option<impl std::fmt::Display>) -> String {
    v.map_or("null".to_owned(), |v| v.to_string())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use strims_binmap::Bin;
    use strims_node_core::{ChannelInfo, RunnerMetrics, RunnerPeerInfo, StoreInfo, SwarmInfo};
    use strims_ppspp::{MetricsSnapshot, PushStats, SwarmId};

    use super::*;

    /// A node of `controller` with one swarm of `channels` channels, one
    /// of them to host 2, and the legacy controller's stats of it where
    /// `stats`.
    fn metrics(controller: SwarmControllerKind, channels: usize, stats: bool) -> NodeMetrics {
        let swarm = SwarmKey::default();
        let mut m = NodeMetrics::default();
        m.driver.bytes_written = 5_000;
        m.runner = RunnerMetrics {
            controller,
            swarms: vec![SwarmInfo {
                swarm,
                id: SwarmId::new(&[1]),
                label: String::new(),
                channels,
                store: StoreInfo {
                    ready: true,
                    tail: Bin(0),
                    next: Bin(2),
                    window: 16,
                    readable_seq: 1,
                },
                uplink: None,
                scheduler: None,
                push: stats.then(|| PushStats {
                    hits: 7,
                    children: 2,
                    ..PushStats::default()
                }),
                parent_hosts: Vec::new(),
                seed_allocation: None,
                readers: 1,
                readers_waiting: 0,
                publishers: 0,
            }],
            peers: vec![RunnerPeerInfo {
                host_id: HostId([2, 0, 0, 0]),
                qos_weight: None,
                queues: None,
                metrics: MetricsSnapshot::default(),
                useful: 0,
                writer: None,
                channels: vec![ChannelInfo {
                    swarm,
                    channel: 1,
                    peer_channel: 2,
                    metrics: MetricsSnapshot::default(),
                    stats: None,
                    scheduler: None,
                }],
            }],
            ..RunnerMetrics::default()
        };
        m
    }

    fn index(h: &HostId) -> Option<usize> {
        Some(h.0[0] as usize)
    }

    /// Under another controller than the legacy one, a swarm with channels
    /// has its transfers, the legacy controller's counters `None` and
    /// written `null`, the runner's there; without channels it has none.
    /// Under the legacy one a swarm without its scheduler has none.
    #[test]
    fn another_controllers_transfers_lack_the_legacy_counters() {
        let other = SwarmControllerKind::unregistered("other");
        let swarm = SwarmKey::default();
        let x = TransferSample::of(&metrics(other, 1, false), swarm, index).unwrap();
        assert_eq!(
            (x.chunks_sent, x.hits, x.children, x.parents),
            (None, None, None, None)
        );
        assert_eq!((&x.parent_peers, &x.parent_lag), (&None, &None));
        let p = x.peers[0];
        assert_eq!(p.peer, Some(2));
        assert_eq!(
            (p.queued, p.cwnd, p.rtt_ms, p.pending),
            (None, None, None, None)
        );
        assert_eq!(x.overhead, 5_000);
        let json: serde_json::Value = serde_json::from_str(&x.json()).unwrap();
        for k in [
            "chunks_sent",
            "hits",
            "children",
            "parent_peers",
            "parent_lag",
        ] {
            assert!(json[k].is_null(), "{k}");
        }
        assert!(json["peers"][0]["queued"].is_null());
        assert!(json["peers"][0]["cwnd"].is_null());
        assert_eq!(json["peers"][0]["sent"], 0);
        assert_eq!(json["overhead"], 5_000);
        assert_eq!(
            TransferSample::of(&metrics(other, 0, false), swarm, index),
            None
        );
        let legacy = SwarmControllerKind::LEGACY;
        assert_eq!(
            TransferSample::of(&metrics(legacy, 1, true), swarm, index),
            None
        );
    }
}
