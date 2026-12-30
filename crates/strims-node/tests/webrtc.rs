// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! WebRTC links made by peer exchange, on real localhost sockets (UDP for
//! WebRTC, TCP and WebSocket for the relay).
//!
//! a and c have no listeners, only WebRTC (as browser nodes): a dials b
//! over TCP, c dials b over WebSocket. Then
//!
//! - `connect_peer` from a to c trades session descriptions through b, and
//!   a direct WebRTC link comes up (`PeerAdded` with `LinkKind::WebRtc` on
//!   both sides, a's exchange `Connected`);
//! - b shuts down, so a and c share only the new link;
//! - vpn messages go both ways over it in one hop;
//! - a publishes a 4 MiB ppspp stream that c downloads over it,
//!   byte-exact from offset 0.
//!
//! Plus the configuration errors, and changes of the listen addresses, with
//! the STUN lookups they bring.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    // the test shares its scripted lookups with the node's tasks
    clippy::disallowed_types
)]

use std::future::Future;
use std::io;
use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;

use strims_base::rng::det_rng;
use strims_crypto::key_from_seed;
use strims_node::{
    DeliveryMode, ExchangeOutcome, HostId, LinkKind, Net, NetworkId, NetworkOptions, Node,
    NodeConfig, NodeError, NodeEvent, NodeEvents, OldLinks, SwarmId, SwarmOptions, SystemClock,
    TcpOptions, TokioNet, WebRtcConfig, WebRtcSocket, WriterOptions,
};
use strims_ppspp::SwarmControllerKind;

const VPN_PORT: u16 = 10_000;
const APP_PORT: u16 = 20_000;
const STREAM_LEN: usize = 4 * 1024 * 1024;
const STEP: StdDuration = StdDuration::from_secs(20);

struct TestNode {
    node: Node,
    net: NetworkId,
    events: NodeEvents,
    seen: Vec<NodeEvent>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// TCP and WebSocket listeners, no WebRTC.
    Relay,
    /// WebRTC only, no listeners.
    Browser,
}

impl TestNode {
    async fn spawn(i: u8, role: Role) -> TestNode {
        TestNode::spawn_with(i, role, |_| {}).await
    }

    async fn spawn_with(i: u8, role: Role, f: impl FnOnce(&mut NodeConfig)) -> TestNode {
        TestNode::spawn_on(TokioNet, i, role, f).await
    }

    async fn spawn_on(
        on: impl Net,
        i: u8,
        role: Role,
        f: impl FnOnce(&mut NodeConfig),
    ) -> TestNode {
        let mut config = NodeConfig::new(key_from_seed(&[i; 32]), u64::from(i));
        config.label = format!("node-{i}");
        match role {
            Role::Relay => {
                config.tcp_listen = Some("127.0.0.1:0".to_owned());
                config.ws_listen = Some("127.0.0.1:0".to_owned());
            }
            Role::Browser => {
                config.webrtc = WebRtcConfig::local(["127.0.0.1:0".to_owned()]);
            }
        }
        config.allow_insecure_ws = true;
        config.max_peers = 16;
        f(&mut config);
        let (node, events) = Node::spawn(config, on, SystemClock).await.unwrap();
        if role == Role::Browser {
            assert_eq!(node.webrtc_sockets().await.unwrap().len(), 1);
            assert_eq!(node.tcp_uri(), None);
        }
        let net = node
            .add_network(
                &key_from_seed(&[0xee; 32]).public,
                NetworkOptions {
                    auto_bind_port: Some(VPN_PORT),
                },
            )
            .await
            .unwrap();
        node.set_vpn_handler(net, APP_PORT).await.unwrap();
        TestNode {
            node,
            net,
            events,
            seen: Vec::new(),
        }
    }

    /// Waits for an event matching `f`, keeping the others.
    async fn wait(&mut self, what: &str, mut f: impl FnMut(&NodeEvent) -> bool) -> NodeEvent {
        if let Some(i) = self.seen.iter().position(&mut f) {
            return self.seen.remove(i);
        }
        let res = tokio::time::timeout(STEP, async {
            loop {
                let e = self.events.recv().await.expect("node stopped");
                if f(&e) {
                    return e;
                }
                self.seen.push(e);
            }
        })
        .await;
        res.unwrap_or_else(|_| panic!("timed out waiting for {what}; seen {:?}", self.seen))
    }

    async fn peer_added(&mut self, who: &str, peer: HostId) -> strims_node::PeerInfo {
        match self
            .wait(
                who,
                |e| matches!(e, NodeEvent::PeerAdded(p) if p.host_id == peer),
            )
            .await
        {
            NodeEvent::PeerAdded(p) => p,
            _ => unreachable!(),
        }
    }

    async fn message(&mut self, who: &str, body: &[u8]) -> strims_node::Delivery<u16> {
        match self
            .wait(
                who,
                |e| matches!(e, NodeEvent::Message(d) if d.body == body),
            )
            .await
        {
            NodeEvent::Message(d) => d,
            _ => unreachable!(),
        }
    }
}

fn stream_bytes(len: usize) -> Vec<u8> {
    let mut rng = det_rng(4242);
    let mut b = vec![0u8; len];
    rand_core::Rng::fill_bytes(&mut rng, &mut b);
    b
}

#[tokio::test]
async fn webrtc_link_through_peer_exchange() {
    let mut a = TestNode::spawn(1, Role::Browser).await;
    let mut b = TestNode::spawn(2, Role::Relay).await;
    let mut c = TestNode::spawn(3, Role::Browser).await;
    let (a_id, b_id, c_id) = (a.node.host_id(), b.node.host_id(), c.node.host_id());

    // a and c meet only through b.
    assert_eq!(a.node.dial(b.node.tcp_uri().unwrap()).await.unwrap(), b_id);
    assert_eq!(c.node.dial(b.node.ws_uri().unwrap()).await.unwrap(), b_id);
    a.peer_added("a: b", b_id).await;
    c.peer_added("c: b", b_id).await;
    b.peer_added("b: a", a_id).await;
    b.peer_added("b: c", c_id).await;

    // Peer exchange: a offers, c answers, both through b; only WebRTC
    // descriptions are on offer.
    let started = tokio::time::Instant::now();
    assert!(a.node.connect_peer(a.net, c_id).await.unwrap());
    let pa = a.peer_added("a: c over webrtc", c_id).await;
    assert_eq!((pa.kind, pa.dialed), (LinkKind::WebRtc, true));
    assert_eq!(pa.profile_key, key_from_seed(&[3; 32]).public);
    let pc = c.peer_added("c: a over webrtc", a_id).await;
    assert_eq!((pc.kind, pc.dialed), (LinkKind::WebRtc, false));
    match a
        .wait(
            "a: exchange",
            |e| matches!(e, NodeEvent::ExchangeClosed { host_id, .. } if *host_id == c_id),
        )
        .await
    {
        NodeEvent::ExchangeClosed { outcome, .. } => {
            assert_eq!(outcome, ExchangeOutcome::Connected)
        }
        _ => unreachable!(),
    }
    eprintln!("webrtc link up in {:?}", started.elapsed());

    // Only the new link is left.
    b.node.shutdown().await.unwrap();
    a.wait(
        "a: b gone",
        |e| matches!(e, NodeEvent::PeerRemoved { host_id } if *host_id == b_id),
    )
    .await;
    c.wait(
        "c: b gone",
        |e| matches!(e, NodeEvent::PeerRemoved { host_id } if *host_id == b_id),
    )
    .await;
    for n in [&a, &c] {
        let peers = n.node.peers().await.unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].kind, LinkKind::WebRtc);
    }

    // vpn both ways, directly.
    a.node
        .send(a.net, c_id, APP_PORT, APP_PORT, b"a to c".to_vec())
        .await
        .unwrap();
    let d = c.message("c: message", b"a to c").await;
    assert_eq!((d.src, d.hops), (a_id, 1));
    c.node
        .send(c.net, a_id, APP_PORT, APP_PORT, b"c to a".to_vec())
        .await
        .unwrap();
    let d = a.message("a: message", b"c to a").await;
    assert_eq!((d.src, d.hops), (c_id, 1));

    // A 4 MiB stream a → c over the data channel.
    let options = SwarmOptions {
        live_window: 1 << 13,
        delivery_mode: DeliveryMode::MANDATORY,
        ..Default::default()
    };
    let swarm_key = key_from_seed(&[0x55; 32]);
    let (sa, id, mut writer) = a
        .node
        .create_swarm(WriterOptions {
            swarm_options: options.clone(),
            key: swarm_key.clone(),
        })
        .await
        .unwrap();
    assert_eq!(id, SwarmId::new(&swarm_key.public));
    let sc = c.node.add_swarm(id, options).await.unwrap();
    let mut reader = c.node.open_reader(sc).await.unwrap();
    a.node.run_swarm(c_id, sa, 1, 1).await.unwrap();
    c.node.run_swarm(a_id, sc, 1, 1).await.unwrap();

    let data = stream_bytes(STREAM_LEN);
    let started = tokio::time::Instant::now();
    let write = {
        let data = data.clone();
        tokio::spawn(async move {
            for chunk in data.chunks(64 * 1024) {
                writer.write(chunk).await.unwrap();
            }
            writer.flush().await.unwrap();
            writer
        })
    };
    let mut out = vec![0u8; STREAM_LEN];
    tokio::time::timeout(StdDuration::from_secs(120), reader.read_exact(&mut out))
        .await
        .expect("stream timed out")
        .unwrap();
    let elapsed = started.elapsed();
    let _writer = write.await.unwrap();
    assert!(out == data, "stream bytes differ");

    let ma = a.node.metrics().await.unwrap();
    let mc = c.node.metrics().await.unwrap();
    eprintln!(
        "4 MiB over webrtc in {elapsed:?}; a wrote {} link bytes in {} datagrams ({} udp bytes), c read {} link bytes",
        ma.driver.bytes_written,
        ma.driver.udp_datagrams_written,
        ma.driver.udp_bytes_written,
        mc.driver.bytes_read
    );
    for (name, m) in [("a", &ma), ("c", &mc)] {
        assert_eq!(m.links.len(), 1, "{name}");
        assert_eq!(m.links[0].kind, LinkKind::WebRtc, "{name}");
        assert_eq!(m.driver.webrtc_connections, 1, "{name}");
        assert_eq!(m.driver.webrtc_opened, 1, "{name}");
        assert_eq!(m.driver.transfer_errors, 0, "{name}");
        assert_eq!(m.driver.udp_send_dropped, 0, "{name}");
    }
    // The stream (plus ppspp's overhead) went over the data channel.
    assert!(ma.links[0].metrics.write_bytes > STREAM_LEN as u64);
    assert!(ma.driver.udp_bytes_written > STREAM_LEN as u64);

    // Closing the link closes the connection on both sides.
    assert!(a.node.close_peer(c_id).await.unwrap());
    c.wait(
        "c: a gone",
        |e| matches!(e, NodeEvent::PeerRemoved { host_id } if *host_id == a_id),
    )
    .await;
    let mc = c.node.metrics().await.unwrap();
    assert_eq!(mc.driver.webrtc_closed, 1);
    assert!(mc.links.is_empty());
    a.node.shutdown().await.unwrap();
    c.node.shutdown().await.unwrap();
}

/// A WebRTC link stops writing at `max_buffered_amount`, so a fast
/// publisher's data waits in QoS, and the stream still arrives whole. The
/// swarm runs the legacy controller, whose sends outrun the link; flow's
/// pacing keeps under the cap.
#[tokio::test]
async fn webrtc_links_cap_the_buffered_amount() {
    const CAP: usize = 32 * 1024;
    const LEN: usize = 2 * 1024 * 1024;
    let mut a = TestNode::spawn_with(1, Role::Browser, |c| {
        c.webrtc.max_buffered_amount = CAP;
        c.swarm_controller = SwarmControllerKind::LEGACY;
    })
    .await;
    let b = TestNode::spawn(2, Role::Relay).await;
    let mut c = TestNode::spawn_with(3, Role::Browser, |c| {
        c.swarm_controller = SwarmControllerKind::LEGACY;
    })
    .await;
    let (a_id, b_id, c_id) = (a.node.host_id(), b.node.host_id(), c.node.host_id());
    assert_eq!(a.node.dial(b.node.tcp_uri().unwrap()).await.unwrap(), b_id);
    assert_eq!(c.node.dial(b.node.ws_uri().unwrap()).await.unwrap(), b_id);
    assert!(a.node.connect_peer(a.net, c_id).await.unwrap());
    assert_eq!(a.peer_added("a: c", c_id).await.kind, LinkKind::WebRtc);
    c.peer_added("c: a", a_id).await;

    let options = SwarmOptions {
        live_window: 1 << 12,
        delivery_mode: DeliveryMode::MANDATORY,
        ..Default::default()
    };
    let swarm_key = key_from_seed(&[0x56; 32]);
    let (sa, id, mut writer) = a
        .node
        .create_swarm(WriterOptions {
            swarm_options: options.clone(),
            key: swarm_key,
        })
        .await
        .unwrap();
    let sc = c.node.add_swarm(id, options).await.unwrap();
    let mut reader = c.node.open_reader(sc).await.unwrap();
    a.node.run_swarm(c_id, sa, 1, 1).await.unwrap();
    c.node.run_swarm(a_id, sc, 1, 1).await.unwrap();

    let data = stream_bytes(LEN);
    let write = {
        let data = data.clone();
        tokio::spawn(async move {
            for chunk in data.chunks(64 * 1024) {
                writer.write(chunk).await.unwrap();
            }
            writer.flush().await.unwrap();
            writer
        })
    };
    let sample = {
        let node = a.node.clone();
        tokio::spawn(async move {
            let (mut max, mut blocked, mut samples) = (0, 0, 0);
            loop {
                let Ok(m) = node.metrics().await else { break };
                let Some(l) = m.links.iter().find(|l| l.kind == LinkKind::WebRtc) else {
                    break;
                };
                max = max.max(l.buffered_amount);
                blocked += usize::from(l.write_blocked);
                samples += 1;
                if l.metrics.write_bytes > LEN as u64 {
                    break;
                }
                tokio::time::sleep(StdDuration::from_millis(1)).await;
            }
            (max, blocked, samples)
        })
    };
    let mut out = vec![0u8; LEN];
    tokio::time::timeout(StdDuration::from_secs(120), reader.read_exact(&mut out))
        .await
        .expect("stream timed out")
        .unwrap();
    let _writer = write.await.unwrap();
    assert!(out == data, "stream bytes differ");
    let (max, blocked, samples) = sample.await.unwrap();
    eprintln!(
        "buffered amount: max {max} of {CAP} over {samples} samples, {blocked} samples at the cap"
    );
    assert!(max <= CAP, "{max} > {CAP}");
    assert!(blocked > 0, "the cap never bound");
    for n in [&a, &b, &c] {
        n.node.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn webrtc_config_errors() {
    let config = |webrtc: WebRtcConfig| {
        let mut c = NodeConfig::new(key_from_seed(&[9; 32]), 9);
        c.webrtc = webrtc;
        c
    };
    // Enabled without a socket.
    let err = Node::spawn(config(WebRtcConfig::local([])), TokioNet, SystemClock)
        .await
        .unwrap_err();
    assert!(matches!(err, NodeError::Config(_)), "{err:?}");
    // A wildcard socket advertises nothing without a host ip...
    let err = Node::spawn(
        config(WebRtcConfig::local(["0.0.0.0:0".to_owned()])),
        TokioNet,
        SystemClock,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, NodeError::Config(_)), "{err:?}");
    // ...and works with one (the node's public ip by default).
    let mut c = config(WebRtcConfig::local(["0.0.0.0:0".to_owned()]));
    c.public_ip = Some("127.0.0.1".parse().unwrap());
    let (node, _events) = Node::spawn(c, TokioNet, SystemClock).await.unwrap();
    assert!(
        node.webrtc_sockets().await.unwrap()[0]
            .addr
            .ip()
            .is_unspecified()
    );
    node.shutdown().await.unwrap();
}

fn any_port() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

async fn sockets(n: &TestNode) -> Vec<WebRtcSocket> {
    n.node.webrtc_sockets().await.unwrap()
}

/// The one address `n` takes new WebRTC links on.
async fn listening(n: &TestNode) -> SocketAddr {
    let active: Vec<_> = sockets(n)
        .await
        .into_iter()
        .filter(|s| !s.draining)
        .collect();
    let [s] = active[..] else {
        panic!("one address: {active:?}");
    };
    s.addr
}

/// Waits until `n` has let go of `addr`, and another socket can take it.
async fn released(n: &TestNode, addr: SocketAddr) {
    tokio::time::timeout(STEP, async {
        while sockets(n).await.iter().any(|s| s.addr == addr) || UdpSocket::bind(addr).is_err() {
            tokio::time::sleep(StdDuration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{addr} is still bound"));
}

/// Links `from` to `to` over WebRTC, through the relay both dialed.
async fn link(from: &mut TestNode, to: &mut TestNode) {
    let (f, t) = (from.node.host_id(), to.node.host_id());
    assert!(from.node.connect_peer(from.net, t).await.unwrap());
    assert_eq!(from.peer_added("offerer", t).await.kind, LinkKind::WebRtc);
    assert_eq!(to.peer_added("answerer", f).await.kind, LinkKind::WebRtc);
}

/// A relay, and `N` WebRTC nodes that know each other only through it.
async fn star<const N: usize>() -> (TestNode, [TestNode; N]) {
    let mut relay = TestNode::spawn(100, Role::Relay).await;
    let mut nodes = Vec::new();
    for i in 0..N {
        let mut n = TestNode::spawn(u8::try_from(i).unwrap() + 1, Role::Browser).await;
        let id = n.node.dial(relay.node.tcp_uri().unwrap()).await.unwrap();
        n.peer_added("relay", id).await;
        relay.peer_added("node", n.node.host_id()).await;
        nodes.push(n);
    }
    (relay, nodes.try_into().ok().unwrap())
}

/// Under `OldLinks::Drain` a stream crosses the change whole, new links are
/// on the new address, and the old socket closes with its last link.
#[tokio::test]
async fn a_drained_address_keeps_its_links_until_they_end() {
    const LEN: usize = 2 * 1024 * 1024;
    let (_relay, [mut a, mut c, mut d]) = star::<3>().await;
    let (a_id, c_id) = (a.node.host_id(), c.node.host_id());
    link(&mut a, &mut c).await;
    let old = listening(&a).await;

    let options = SwarmOptions {
        live_window: 1 << 12,
        delivery_mode: DeliveryMode::MANDATORY,
        ..Default::default()
    };
    let (sa, id, mut writer) = a
        .node
        .create_swarm(WriterOptions {
            swarm_options: options.clone(),
            key: key_from_seed(&[0x57; 32]),
        })
        .await
        .unwrap();
    let sc = c.node.add_swarm(id, options).await.unwrap();
    let mut reader = c.node.open_reader(sc).await.unwrap();
    a.node.run_swarm(c_id, sa, 1, 1).await.unwrap();
    c.node.run_swarm(a_id, sc, 1, 1).await.unwrap();
    let data = stream_bytes(LEN);
    let mut out = vec![0u8; LEN];
    let (before, after) = data.split_at(LEN / 2);
    writer.write(before).await.unwrap();
    writer.flush().await.unwrap();
    let step = StdDuration::from_secs(60);
    tokio::time::timeout(step, reader.read_exact(&mut out[..LEN / 4]))
        .await
        .expect("before the change")
        .unwrap();

    let set = a
        .node
        .set_webrtc_listen(vec![any_port()], OldLinks::Drain)
        .await
        .unwrap();
    let new = listening(&a).await;
    assert_ne!(new, old);
    assert_eq!(
        set,
        [(old, true), (new, false)].map(|(addr, draining)| WebRtcSocket { addr, draining })
    );

    writer.write(after).await.unwrap();
    writer.flush().await.unwrap();
    tokio::time::timeout(step, reader.read_exact(&mut out[LEN / 4..]))
        .await
        .expect("after the change")
        .unwrap();
    assert!(out == data, "stream bytes differ");
    assert_eq!(a.node.metrics().await.unwrap().driver.webrtc_closed, 0);

    link(&mut a, &mut d).await;
    assert_eq!(sockets(&a).await.len(), 2);
    assert!(a.node.close_peer(c_id).await.unwrap());
    released(&a, old).await;
    // The link on the new address outlives the old socket.
    let d_id = d.node.host_id();
    let send = a
        .node
        .send(a.net, d_id, APP_PORT, APP_PORT, b"still".to_vec());
    send.await.unwrap();
    assert_eq!(d.message("d: message", b"still").await.hops, 1);
}

/// Under `OldLinks::Close` the links end at once and the socket with them,
/// and the peers can link again.
#[tokio::test]
async fn a_closed_address_ends_its_links() {
    let (_relay, [mut a, mut c]) = star::<2>().await;
    let a_id = a.node.host_id();
    link(&mut a, &mut c).await;
    let c_id = c.node.host_id();
    let old = listening(&a).await;
    a.node
        .set_webrtc_listen(vec![any_port()], OldLinks::Close)
        .await
        .unwrap();
    a.wait(
        "a: c gone",
        |e| matches!(e, NodeEvent::PeerRemoved { host_id } if *host_id == c_id),
    )
    .await;
    c.wait(
        "c: a gone",
        |e| matches!(e, NodeEvent::PeerRemoved { host_id } if *host_id == a_id),
    )
    .await;
    released(&a, old).await;
    link(&mut a, &mut c).await;
    assert_eq!(sockets(&a).await.len(), 1);
}

/// An address that has a socket keeps it, and its links, in a later set.
#[tokio::test]
async fn a_draining_address_can_be_taken_back() {
    let (_relay, [mut a, mut c]) = star::<2>().await;
    link(&mut a, &mut c).await;
    let old = listening(&a).await;
    let listen = |addr, old_links| a.node.set_webrtc_listen(vec![addr], old_links);
    listen(any_port(), OldLinks::Drain).await.unwrap();
    let other = listening(&a).await;
    let set = listen(old, OldLinks::Close).await.unwrap();
    assert_eq!(
        set,
        [WebRtcSocket {
            addr: old,
            draining: false
        }]
    );
    released(&a, other).await;
    assert_eq!(a.node.metrics().await.unwrap().driver.webrtc_closed, 0);
}

/// A scope id, which a bound address doesn't show, makes it no other.
#[tokio::test]
async fn a_scoped_address_keeps_its_socket() {
    let Ok(free) = UdpSocket::bind("[::1]:0") else {
        return; // no IPv6 here
    };
    let port = free.local_addr().unwrap().port();
    drop(free);
    let n = TestNode::spawn(1, Role::Browser).await;
    let scoped = SocketAddrV6::new(Ipv6Addr::LOCALHOST, port, 0, 1).into();
    let listen = || n.node.set_webrtc_listen(vec![scoped], OldLinks::Close);
    let first = listen().await.unwrap();
    assert_eq!(listen().await.unwrap(), first);
}

#[tokio::test]
async fn a_change_that_fails_changes_nothing() {
    let n = TestNode::spawn(1, Role::Browser).await;
    let before = sockets(&n).await;
    let listen = |addrs: Vec<SocketAddr>| n.node.set_webrtc_listen(addrs, OldLinks::Close);

    let taken = UdpSocket::bind(any_port()).unwrap();
    let taken = (taken.local_addr().unwrap(), taken);
    let free = {
        let s = UdpSocket::bind(any_port()).unwrap();
        s.local_addr().unwrap()
    };
    let e = listen(vec![free, taken.0]).await.unwrap_err();
    assert!(
        matches!(&e, NodeError::Io(m) if m.contains(&taken.0.to_string())),
        "{e:?}"
    );
    assert_eq!(sockets(&n).await, before);
    // The socket it did bind is closed.
    UdpSocket::bind(free).unwrap();

    for bad in [vec![], vec!["0.0.0.0:0".parse().unwrap()], vec![free, free]] {
        let e = listen(bad).await.unwrap_err();
        assert!(matches!(e, NodeError::Config(_)), "{e:?}");
    }
    assert_eq!(sockets(&n).await, before);

    // One change at a time.
    let (first, second) = tokio::join!(listen(vec![any_port()]), listen(vec![any_port()]));
    assert_eq!(first.unwrap().len(), 1);
    assert!(matches!(second, Err(NodeError::Busy(_))), "{second:?}");
    assert_ne!(sockets(&n).await, before);

    let off = TestNode::spawn(2, Role::Relay).await;
    let e = off
        .node
        .set_webrtc_listen(vec![any_port()], OldLinks::Drain)
        .await
        .unwrap_err();
    assert!(matches!(e, NodeError::Unsupported(_)), "{e:?}");
    assert!(sockets(&off).await.is_empty());
}

/// Real sockets, where every host name resolves to `stun`.
#[derive(Clone)]
struct NamedNet {
    stun: Arc<Mutex<SocketAddr>>,
    lookups: Arc<Mutex<usize>>,
}

impl Net for NamedNet {
    type TcpStream = <TokioNet as Net>::TcpStream;
    type TcpListener = <TokioNet as Net>::TcpListener;
    type UdpSocket = <TokioNet as Net>::UdpSocket;

    fn tcp_connect(
        &self,
        addr: String,
    ) -> impl Future<Output = io::Result<Self::TcpStream>> + Send {
        TokioNet.tcp_connect(addr)
    }

    fn tcp_bind(&self, addr: String) -> impl Future<Output = io::Result<Self::TcpListener>> + Send {
        TokioNet.tcp_bind(addr)
    }

    fn tcp_accept<'a>(
        &'a self,
        listener: &'a Self::TcpListener,
    ) -> impl Future<Output = io::Result<(Self::TcpStream, SocketAddr)>> + Send + 'a {
        TokioNet::tcp_accept(&TokioNet, listener)
    }

    fn tcp_listener_addr(&self, listener: &Self::TcpListener) -> io::Result<SocketAddr> {
        TokioNet.tcp_listener_addr(listener)
    }

    fn peer_addr(&self, stream: &Self::TcpStream) -> Option<SocketAddr> {
        TokioNet.peer_addr(stream)
    }

    fn configure_tcp(&self, stream: &Self::TcpStream, options: &TcpOptions) -> io::Result<()> {
        TokioNet.configure_tcp(stream, options)
    }

    fn udp_bind(&self, addr: String) -> impl Future<Output = io::Result<Self::UdpSocket>> + Send {
        TokioNet.udp_bind(addr)
    }

    fn udp_send_to<'a>(
        &'a self,
        socket: &'a Self::UdpSocket,
        buf: &'a [u8],
        to: SocketAddr,
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        TokioNet::udp_send_to(&TokioNet, socket, buf, to)
    }

    fn udp_recv_from<'a>(
        &'a self,
        socket: &'a Self::UdpSocket,
        buf: &'a mut [u8],
    ) -> impl Future<Output = io::Result<(usize, SocketAddr)>> + Send + 'a {
        TokioNet::udp_recv_from(&TokioNet, socket, buf)
    }

    fn udp_local_addr(&self, socket: &Self::UdpSocket) -> io::Result<SocketAddr> {
        TokioNet.udp_local_addr(socket)
    }

    fn resolve(
        &self,
        _host: String,
        _port: u16,
    ) -> impl Future<Output = io::Result<Vec<SocketAddr>>> + Send {
        *self.lookups.lock().unwrap() += 1;
        std::future::ready(Ok(vec![*self.stun.lock().unwrap()]))
    }
}

/// A STUN server that maps each client to its own address. Returns its
/// address and the clients that asked.
fn stun_server() -> (SocketAddr, Arc<Mutex<Vec<SocketAddr>>>) {
    let sock = UdpSocket::bind(any_port()).unwrap();
    let addr = sock.local_addr().unwrap();
    sock.set_nonblocking(true).unwrap();
    let sock = tokio::net::UdpSocket::from_std(sock).unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    tokio::spawn(async move {
        let mut buf = [0; 1500];
        while let Ok((n, from)) = sock.recv_from(&mut buf).await {
            seen.lock().unwrap().push(from);
            let SocketAddr::V4(client) = from else {
                continue;
            };
            assert_eq!(buf[..2], [0, 1], "a binding request");
            assert!(n >= 20);
            // The request's cookie and transaction, then XOR-MAPPED-ADDRESS.
            let mut m = vec![1, 1, 0, 12];
            m.extend_from_slice(&buf[4..20]);
            m.extend_from_slice(&[0, 0x20, 0, 8, 0, 1]);
            let xor =
                |b: &[u8]| -> Vec<u8> { b.iter().zip(&buf[4..8]).map(|(a, k)| a ^ k).collect() };
            m.extend(xor(&client.port().to_be_bytes()));
            m.extend(xor(&client.ip().octets()));
            let _ = sock.send_to(&m, from).await;
        }
    });
    (addr, asked)
}

/// A change resolves the STUN servers again, and a link made after it asks
/// the address they have then from the new socket.
#[tokio::test]
async fn a_change_resolves_the_stun_servers_again() {
    let (old_stun, old_asked) = stun_server();
    let (new_stun, new_asked) = stun_server();
    let net = NamedNet {
        stun: Arc::new(Mutex::new(old_stun)),
        lookups: Arc::default(),
    };
    let lookups = async |n: usize| {
        tokio::time::timeout(STEP, async {
            while *net.lookups.lock().unwrap() < n {
                tokio::time::sleep(StdDuration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("lookup {n}"));
        // The node takes the answer.
        tokio::time::sleep(StdDuration::from_millis(50)).await;
        assert_eq!(*net.lookups.lock().unwrap(), n);
    };

    let relay = TestNode::spawn(100, Role::Relay).await;
    let mut a = TestNode::spawn_on(net.clone(), 1, Role::Browser, |c| {
        c.webrtc.endpoint.ice_servers = Some(vec!["stun:stun.test".to_owned()]);
    })
    .await;
    let mut c = TestNode::spawn(2, Role::Browser).await;
    for n in [&mut a, &mut c] {
        let id = n.node.dial(relay.node.tcp_uri().unwrap()).await.unwrap();
        n.peer_added("relay", id).await;
    }
    lookups(1).await;
    link(&mut a, &mut c).await;
    let first = listening(&a).await;
    assert_eq!(*old_asked.lock().unwrap(), [first]);

    *net.stun.lock().unwrap() = new_stun;
    let taken = UdpSocket::bind(any_port()).unwrap();
    let listen = |addr| a.node.set_webrtc_listen(vec![addr], OldLinks::Close);
    listen(taken.local_addr().unwrap()).await.unwrap_err();
    lookups(1).await;

    listen(any_port()).await.unwrap();
    lookups(2).await;
    let (a_id, c_id) = (a.node.host_id(), c.node.host_id());
    for (n, gone) in [(&mut a, c_id), (&mut c, a_id)] {
        n.wait(
            "peer gone",
            |e| matches!(e, NodeEvent::PeerRemoved { host_id } if *host_id == gone),
        )
        .await;
    }
    link(&mut a, &mut c).await;
    let second = listening(&a).await;
    assert_ne!(second, first);
    assert_eq!(*new_asked.lock().unwrap(), [second]);
    assert_eq!(*old_asked.lock().unwrap(), [first]);
}
