// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The controller: a turmoil client that samples every node's metrics (and
//! the run's heap) every `Scenario::sample_every`, folds their runner,
//! link and network stats every `Scenario::stats_every`, generates vpn
//! probes, and ends the run after `Scenario::duration` with a final
//! snapshot.

use std::rc::Rc;
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::FuturesOrdered;
use rand_core::Rng;
use strims_node::{HashTableGetOptions, Node, NodeMetrics, SwarmKey};
use strims_ppspp::SwarmControllerKind;
use tokio::task::spawn_local;

use crate::APP_PORT;
use crate::report::LookupPhase;
use crate::spec::{HostIx, VpnProbes};
use crate::stats::Answer;
use crate::world::{HASH_TABLE_SALT, PEER_INDEX_KEY, World, sim_now, sim_now_ms};

const CALL_TIMEOUT: Duration = Duration::from_secs(2);
/// vpn lookups wait this long for an answer.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(4);

pub(crate) async fn controller(w: Rc<World>) -> turmoil::Result {
    if let Some(p) = w.spec.probes.clone() {
        spawn_local(probes(w.clone(), p));
    }
    let end = w.spec.duration;
    let (every, stats_every) = w.spec.cadences();
    let (mut next_full, mut next_stats) = (every, stats_every);
    loop {
        let next = next_full.min(next_stats);
        if next >= end {
            break;
        }
        tokio::time::sleep(next.saturating_sub(sim_now())).await;
        let full = next >= next_full;
        sample(&w, full, false).await;
        if full {
            next_full += every;
        }
        if next >= next_stats {
            next_stats += stats_every;
        }
        // A round longer than the cadence (each host answers at its next
        // pass) skips the rounds it overran rather than falling behind.
        let now = sim_now();
        while next_full <= now {
            next_full += every;
        }
        while next_stats <= now {
            next_stats += stats_every;
        }
    }
    tokio::time::sleep(end.saturating_sub(sim_now())).await;
    sample(&w, true, true).await;
    Ok(())
}

/// Folds every running node's runner, link and network stats. A `full`
/// sample also stores the metrics, samples the heap, checks the
/// invariants, and logs two lines per host (with more counters on the
/// `last` one). Every node is asked at once, and each answer is folded in
/// host order once the hosts before it are, so a round takes as long as
/// its slowest answer; what the round records of a host is of its own
/// answer, stamped as it came ([`in_host_order`], [`World::answer`]), as
/// a testbed node's line stamps its meter at its own answer. A host that
/// departed before the round isn't sampled: its node's last snapshot, as
/// the node went, holds its counters and logs from its last sample on
/// (`World::observe_stopped`). One that stops or leaves during the round
/// is folded as [`fold`] says.
async fn sample(w: &World, full: bool, last: bool) {
    // A host the live oracle tells is told the truth for the second before
    // now, which its node takes at once, before its sample.
    let ask = |node: Node, told: Option<u64>| async move {
        if let Some(c) = told {
            let _ = tokio::time::timeout(CALL_TIMEOUT, node.set_upload_capacity(Some(c))).await;
        }
        tokio::time::timeout(CALL_TIMEOUT, node.metrics()).await
    };
    let asks = (0..w.spec.hosts.len()).filter_map(|h| {
        let node = w.node(h).filter(|_| !w.departed(h))?;
        let inc = w.incarnation(h);
        let ask = ask(node, w.oracle(h));
        Some((h, async move { (inc, ask.await) }))
    });
    in_host_order(
        asks,
        |h| w.answer(h),
        |h, (inc, answer), at| {
            if let Ok(Ok(m)) = answer {
                fold(w, h, inc, m, at, full, last);
            }
        },
    )
    .await;
    w.loops_round();
    if full {
        w.check_invariants();
    }
}

/// Folds host `h`'s answer `m` to a round that asked its incarnation
/// `inc`, stamped `at` ([`World::observe_stats`]); a `full` sample's also
/// logs its lines and stores its metrics. An answer that came after its
/// incarnation's last snapshot was folded (a crash or an abrupt departure
/// landed between the answer and its fold, or the host departed before it
/// answered) is no sample: only its logs are kept, the snapshot's counters
/// already holding its own.
pub(crate) fn fold(
    w: &World,
    h: HostIx,
    inc: u32,
    m: NodeMetrics,
    at: Answer,
    full: bool,
    last: bool,
) {
    if !w.observe_stats(h, &m, at, inc) || !full {
        return;
    }
    w.log("ctl", metrics_line(w.name(h), &m, last));
    let legacy = w.spec.controller == SwarmControllerKind::LEGACY;
    w.log("ctl", runner_line(w.name(h), &m, &w.swarm_keys(h), legacy));
    w.store_metrics(h, m);
}

/// Waits on every host's ask in `asks` at once, and hands `fold` each
/// answer in host order, once the hosts before it have theirs, with what
/// `stamp` read for its host the moment the answer came: a host's stamp is
/// its own answer's, however long a host before it took.
async fn in_host_order<F: Future, S>(
    asks: impl IntoIterator<Item = (HostIx, F)>,
    stamp: impl Fn(HostIx) -> S,
    mut fold: impl FnMut(HostIx, F::Output, S),
) {
    let stamp = &stamp;
    let mut answers: FuturesOrdered<_> = asks
        .into_iter()
        .map(|(h, ask)| async move {
            let answer = ask.await;
            (h, answer, stamp(h))
        })
        .collect();
    while let Some((h, answer, at)) = answers.next().await {
        fold(h, answer, at);
    }
}

/// The runner's state in one line: peers, the longest data queues (pushes,
/// requests), queue refusals, request deadlines and flight size summed
/// over channels, LEDBAT's window range and longest CTO (those under the
/// `legacy` controller alone), the bytes and blocked links vnic holds,
/// vpn's queued copies, and per swarm the store's next missing chunk, its
/// channels and the push hits and misses.
fn runner_line(name: &str, m: &NodeMetrics, swarms: &[Option<SwarmKey>], legacy: bool) -> String {
    let mut s = format!("{name} runner peers {}", m.runner.peers.len());
    if legacy {
        let (mut queued, mut drops) = ([0usize; 2], 0u64);
        let (mut pending, mut flight, mut cto) = (0usize, 0i64, 0i64);
        let (mut cwnd_min, mut cwnd_max) = (i64::MAX, 0i64);
        for p in &m.runner.peers {
            if let Some(q) = p.queues {
                for (a, b) in queued.iter_mut().zip(q.queued_data) {
                    *a = (*a).max(b);
                }
                drops += q.dropped;
            }
            for s in p.channels.iter().filter_map(|c| c.scheduler.as_ref()) {
                pending += s.pending_requests;
                flight += s.flight_size;
                cto = cto.max(s.cto.as_millis());
                cwnd_min = cwnd_min.min(s.cwnd);
                cwnd_max = cwnd_max.max(s.cwnd);
            }
        }
        s.push_str(&format!(
            " queued {}/{} drops {drops} pending {pending} flight {flight} cwnd {}-{} cto {cto}",
            queued[0],
            queued[1],
            if cwnd_max == 0 { 0 } else { cwnd_min },
            cwnd_max,
        ));
    }
    let link_pending: usize = m.links.iter().map(|l| l.transmit_pending).sum();
    let blocked = m.links.iter().filter(|l| l.write_blocked).count();
    let vpn_queued: usize = m.networks.iter().map(|n| n.queued).sum();
    s.push_str(&format!(
        " links pending {link_pending} blocked {blocked} vpn queued {vpn_queued}"
    ));
    for sw in &m.runner.swarms {
        let Some(i) = swarms.iter().position(|k| *k == Some(sw.swarm)) else {
            continue;
        };
        let next = if sw.store.ready {
            (sw.store.next.0 / 2).to_string()
        } else {
            "-".to_owned()
        };
        s.push_str(&format!(" | s{i} next {next} ch {}", sw.channels));
        if let Some(p) = &sw.push
            && p.mode == strims_ppspp::PushMode::Hybrid
        {
            s.push_str(&format!(" push {}/{}", p.hits, p.misses));
        }
    }
    s
}

/// The node's links and vnic byte counters (more counters on the `last`
/// sample). Trace lines carry no datagram counts or sizes
/// (`DriverMetrics::udp_*`): WebRTC's unseeded DTLS and SCTP change them
/// between runs of a seed.
fn metrics_line(name: &str, m: &NodeMetrics, last: bool) -> String {
    let d = &m.driver;
    let mut s = format!(
        "{name} links {} up {} down {}",
        m.links.len(),
        d.bytes_written,
        d.bytes_read
    );
    if last {
        s.push_str(&format!(
            " frames {}/{} transfer errors {} vpn frame errors {} accept errors {} events dropped {} vpn sent {} relayed {} delivered {} queue full {}",
            m.host.frame_write_count,
            m.host.frame_read_count,
            d.transfer_errors,
            d.vpn_frame_errors,
            d.accept_errors,
            d.events_dropped,
            m.vpn.messages_sent,
            m.vpn.messages_relayed,
            m.vpn.messages_delivered,
            m.vpn.link_queue_full,
        ));
    }
    s
}

/// A running member of the probed network: its index, node and network.
struct Member {
    h: HostIx,
    node: Node,
    net: strims_node::NetworkId,
}

fn members(w: &World, p: &VpnProbes) -> Vec<Member> {
    let Some(spec) = w.spec.networks.get(p.network) else {
        return Vec::new();
    };
    spec.members
        .iter()
        .filter_map(|&h| {
            Some(Member {
                h,
                node: w.node(h).filter(|_| !w.departed(h))?,
                net: w.net(h, p.network)?,
            })
        })
        .collect()
}

/// Two distinct running members, chosen by the run's rng.
fn pick_pair(w: &World, p: &VpnProbes) -> Option<(Member, Member)> {
    let mut m = members(w, p);
    if m.len() < 2 {
        return None;
    }
    let (a, b) = w.with_rng(|r| {
        let n = m.len() as u64;
        let a = r.next_u64() % n;
        let b = (a + 1 + r.next_u64() % (n - 1)) % n;
        (a as usize, b as usize)
    });
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    let mb = m.swap_remove(b);
    let ma = m.swap_remove(a);
    if w.with_rng(|r| r.next_u32() % 2 == 0) {
        Some((ma, mb))
    } else {
        Some((mb, ma))
    }
}

async fn probes(w: Rc<World>, p: VpnProbes) {
    let every = [p.unicast_every, p.lookup_every, p.exchange_every];
    // Kinds without an interval never come due.
    let mut next = every.map(|e| if e.is_some() { p.start } else { p.stop });
    let mut id = 0u64;
    loop {
        let (i, at) = next
            .iter()
            .copied()
            .enumerate()
            .min_by_key(|&(_, t)| t)
            .unwrap_or((0, p.stop));
        if at >= p.stop {
            return;
        }
        tokio::time::sleep(at.saturating_sub(sim_now())).await;
        if let Some(n) = next.get_mut(i) {
            *n += every
                .get(i)
                .copied()
                .flatten()
                .unwrap_or(p.stop)
                .max(Duration::from_millis(10));
        }
        let Some((a, b)) = pick_pair(&w, &p) else {
            continue;
        };
        match i {
            0 => {
                id += 1;
                unicast(&w, id, &a, &b).await;
            }
            1 => {
                spawn_local(get(w.clone(), a.node.clone(), a.net, b.h));
                spawn_local(search(w.clone(), a.node, a.net, b.h));
            }
            _ => exchange(&w, &a, &b).await,
        }
    }
}

async fn unicast(w: &World, id: u64, a: &Member, b: &Member) {
    let Some(dst) = w.host_id(b.h) else {
        return;
    };
    w.probe_sent(id, a.h, b.h);
    let body = format!("probe {id}").into_bytes();
    let sent = tokio::time::timeout(
        CALL_TIMEOUT,
        a.node.send(a.net, dst, APP_PORT, APP_PORT, body),
    )
    .await;
    if !matches!(sent, Ok(Ok(()))) {
        w.log(
            "ctl",
            format!("probe {id} {} -> {} not sent", w.name(a.h), w.name(b.h)),
        );
    }
}

async fn get(w: Rc<World>, node: Node, net: strims_node::NetworkId, target: HostIx) {
    let start = sim_now_ms();
    let key = w.hash_table_key(target).public;
    let want = w.hash_table_value(target);
    let options = HashTableGetOptions {
        disable_cache: true,
        timeout: strims_base::time::Duration::from_secs(3),
    };
    let ok = match node
        .hash_table_get(net, key, HASH_TABLE_SALT.to_vec(), options)
        .await
    {
        Ok(mut g) => matches!(
            tokio::time::timeout(LOOKUP_TIMEOUT, g.next()).await,
            Ok(Some(v)) if v == want
        ),
        Err(_) => false,
    };
    w.lookup_done(start, false, ok);
    w.log(
        "ctl",
        format!(
            "get {} {}",
            w.name(target),
            if ok { "ok" } else { "failed" }
        ),
    );
}

async fn search(w: Rc<World>, node: Node, net: strims_node::NetworkId, target: HostIx) {
    let start = sim_now_ms();
    // A search doesn't look for the node's own peers.
    let mut ok = node
        .peers()
        .await
        .is_ok_and(|p| p.iter().any(|p| w.ix_of(&p.host_id) == Some(target)));
    if !ok
        && let Ok(mut s) = node
            .peer_index_search(
                net,
                PEER_INDEX_KEY.to_vec(),
                w.peer_index_salt(target),
                Some(strims_vpn::peer_index::PEER_INDEX_SEARCH_LIMIT),
            )
            .await
    {
        let found = tokio::time::timeout(LOOKUP_TIMEOUT, async {
            while let Some(host) = s.next().await {
                if w.ix_of(&host.host_id) == Some(target) {
                    return true;
                }
            }
            false
        })
        .await;
        ok = matches!(found, Ok(true));
    }
    w.lookup_done(start, true, ok);
    w.log(
        "ctl",
        format!(
            "search {} {}",
            w.name(target),
            if ok { "ok" } else { "failed" }
        ),
    );
}

async fn exchange(w: &World, a: &Member, b: &Member) {
    let (Some(dst), Some(key)) = (w.host_id(b.h), w.profile_key(b.h)) else {
        return;
    };
    let linked = match a.node.peers().await {
        Ok(peers) => peers.iter().any(|p| p.profile_key == key.public),
        Err(_) => return,
    };
    if linked {
        return;
    }
    if let Ok(Ok(true)) = tokio::time::timeout(CALL_TIMEOUT, a.node.connect_peer(a.net, dst)).await
    {
        w.with_vpn(|v| v.exchanges += 1);
        w.log(
            "ctl",
            format!("exchange {} -> {}", w.name(a.h), w.name(b.h)),
        );
    }
}

/// Splits lookups into 10 s buckets of start time.
pub(crate) fn lookup_phases(w: &World) -> Vec<LookupPhase> {
    let mut lookups = w.st.borrow().lookups.clone();
    lookups.sort_by_key(|&(t, _, _)| t);
    let mut out: Vec<LookupPhase> = Vec::new();
    for (t, search, ok) in lookups {
        let b = t / 10_000;
        let label = format!("{}-{} s", b * 10, b * 10 + 10);
        if out.last().is_none_or(|p| p.label != label) {
            out.push(LookupPhase {
                label,
                ..LookupPhase::default()
            });
        }
        if let Some(p) = out.last_mut() {
            if search {
                p.searches += 1;
                p.searches_ok += u64::from(ok);
            } else {
                p.gets += 1;
                p.gets_ok += u64::from(ok);
            }
        }
    }
    out
}

/// Splits unicast probes into 10 s buckets of send time.
pub(crate) fn unicast_phases(w: &World) -> Vec<(String, u64, u64)> {
    let st = w.st.borrow();
    let mut out: Vec<(String, u64, u64)> = Vec::new();
    for p in st.probes.values() {
        let b = p.sent_ms / 10_000;
        let label = format!("{}-{} s", b * 10, b * 10 + 10);
        match out.last_mut() {
            Some(last) if last.0 == label => {
                last.1 += 1;
                last.2 += u64::from(p.delivered.is_some());
            }
            _ => out.push((label, 1, u64::from(p.delivered.is_some()))),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use std::cell::RefCell;

    use super::*;

    /// Hosts that answer out of host order: each answer is folded in host
    /// order, once every host before it has answered, and stamped at its
    /// own answer, however much later its fold comes. Each `at` is the
    /// stamp's time, each `fold` the fold's, both since the asks.
    #[test]
    fn each_host_is_stamped_at_its_own_answer() {
        let ms = Duration::from_millis;
        let folded = Rc::new(RefCell::new(Vec::new()));
        let tick = crate::spec::Scenario::new("ctl").tick;
        let mut sim = turmoil::Builder::new().tick_duration(tick).build();
        let out = folded.clone();
        sim.client("ctl", async move {
            let asked = sim_now();
            let answers = [30, 5, 10, 5, 40, 2].map(ms);
            let asks = answers.into_iter().enumerate().map(|(h, took)| {
                (h, async move {
                    tokio::time::sleep(took).await;
                    took
                })
            });
            in_host_order(
                asks,
                |_| sim_now() - asked,
                |h, took, at| out.borrow_mut().push((h, took, at, sim_now() - asked)),
            )
            .await;
            Ok(())
        });
        sim.run().unwrap();
        let folded = folded.borrow();
        assert_eq!(folded.len(), 6);
        let mut slowest = Duration::ZERO;
        for (i, &(h, took, at, fold)) in folded.iter().enumerate() {
            assert_eq!(h, i, "folded out of host order: {folded:?}");
            assert!(at >= took && at < took + ms(1), "host {h}: {folded:?}");
            slowest = slowest.max(took);
            assert!(
                fold >= slowest && fold < slowest + ms(1),
                "host {h}: {folded:?}"
            );
        }
        // Hosts 1 to 3 answered before host 0 and were folded behind it, at
        // its answer; host 5 behind host 4's.
        assert!(folded[1].2 < folded[0].2 && folded[5].2 < folded[4].2);
    }

    /// A node's metrics with a peer's queues and a hybrid swarm's push
    /// stats where `legacy`, as the legacy controller keeps them, and
    /// neither as another keeps them.
    fn runner_metrics(legacy: bool) -> (NodeMetrics, SwarmKey) {
        let key = SwarmKey::default();
        let mut m = NodeMetrics::default();
        m.runner.peers.push(strims_node::RunnerPeerInfo {
            host_id: strims_node::HostId([1, 0, 0, 0]),
            qos_weight: None,
            queues: legacy.then_some(strims_ppspp::PeerStats {
                queued_data: [3, 1],
                dropped: 2,
                ..strims_ppspp::PeerStats::default()
            }),
            metrics: strims_ppspp::MetricsSnapshot::default(),
            useful: 0,
            writer: None,
            channels: Vec::new(),
        });
        m.runner.swarms.push(strims_node::SwarmInfo {
            swarm: key,
            id: strims_node::SwarmId::new(&[1]),
            label: String::new(),
            channels: 1,
            store: strims_node::StoreInfo {
                ready: true,
                tail: strims_binmap::Bin(0),
                next: strims_binmap::Bin(8),
                window: 16,
                readable_seq: 0,
            },
            uplink: None,
            scheduler: None,
            push: legacy.then(|| strims_ppspp::PushStats {
                mode: strims_ppspp::PushMode::Hybrid,
                hits: 5,
                misses: 1,
                ..Default::default()
            }),
            parent_hosts: Vec::new(),
            seed_allocation: None,
            readers: 0,
            readers_waiting: 0,
            publishers: 0,
            upload_bytes: 0,
            stream_rate: 0,
        });
        (m, key)
    }

    /// Under the legacy controller the line carries its queues and
    /// windows and the push counters; under another it leaves them out and
    /// keeps the peers, the links, vpn and each swarm's store and channels.
    #[test]
    fn the_runner_line_leaves_another_controllers_out_of_the_legacy_stats() {
        let (m, key) = runner_metrics(true);
        assert_eq!(
            runner_line("v1", &m, &[Some(key)], true),
            "v1 runner peers 1 queued 3/1 drops 2 pending 0 flight 0 cwnd 0-0 cto 0 \
             links pending 0 blocked 0 vpn queued 0 | s0 next 4 ch 1 push 5/1"
        );
        let (m, key) = runner_metrics(false);
        assert_eq!(
            runner_line("v1", &m, &[Some(key)], false),
            "v1 runner peers 1 links pending 0 blocked 0 vpn queued 0 | s0 next 4 ch 1"
        );
    }
}
