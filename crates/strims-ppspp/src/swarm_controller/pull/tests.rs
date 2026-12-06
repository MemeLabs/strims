// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! pull's tests: runners under `pull` on links of a fixed delay, fed by a seed.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use strims_base::rng::det_rng;
use strims_base::time::{Duration, Time};
use strims_binmap::Bin;

use super::ANSWER_WINDOW;
use crate::codec::{
    Cancel, ChannelHeader, ChannelWriter, Message, MessageType, MessageWriter, Request,
};
use crate::store::{self, BufferReader};
use crate::swarm_controller::SwarmControllerKind;
use crate::{
    DeliveryMode, Event, FrameRead, PeerKey, Rewind, Runner, Swarm, SwarmId, SwarmKey,
    SwarmOptions, Writer, WriterOptions,
};

const CHUNK: usize = 1024;
/// Chunks per integrity unit: the seed publishes a unit at a time.
const UNIT: usize = 16;
/// A frame body: room for one chunk and its integrity messages.
const FRAME_BODY: usize = 1536;
/// The simulation's step.
const STEP: Duration = Duration::from_millis(1);
/// Each link's one-way delay.
const DELAY: Duration = Duration::from_millis(20);
/// The seed publishes a unit this often.
const UNIT_EVERY: Duration = Duration::from_millis(50);
/// The channel id every node's channels carry, one swarm per peer.
const CHANNEL: u64 = 1;

fn start() -> Time {
    Time::from_unix_millis(1_700_000_000_000)
}

fn options(mode: DeliveryMode, window: usize) -> SwarmOptions {
    SwarmOptions {
        chunk_size: CHUNK,
        chunks_per_signature: UNIT,
        live_window: window,
        delivery_mode: mode,
        ..SwarmOptions::default_options()
    }
}

fn pull() -> SwarmControllerKind {
    SwarmControllerKind::from_name("pull").unwrap()
}

/// The stream's byte `i`.
fn byte(i: usize) -> u8 {
    (i % 251) as u8 ^ (i / CHUNK) as u8
}

/// One node: a runner with one swarm, and its local reader.
struct Node {
    runner: Runner,
    swarm: SwarmKey,
    reader: BufferReader,
    /// What the reader read.
    read: Vec<u8>,
    /// The stream offset of the reader's first byte.
    start: Option<u64>,
    /// A rewind to this stream offset waits on the backlog.
    rewinding: Option<u64>,
    /// Its peers by node.
    peers: BTreeMap<usize, PeerKey>,
    /// The peers whose writer has a backlog (`Event::Transmit`).
    backlog: BTreeSet<PeerKey>,
}

/// Nodes and the links between them.
struct Net {
    now: Time,
    id: SwarmId,
    writer: Writer,
    nodes: Vec<Node>,
    /// The stream published so far.
    stream: Vec<u8>,
    /// Frames in flight, in arrival order: when, from, to, the body.
    flight: VecDeque<(Time, usize, usize, Vec<u8>)>,
    /// Links (from, to) whose data payloads are lost: the sender announces
    /// and answers nothing that arrives.
    mute: BTreeSet<(usize, usize)>,
}

impl Net {
    /// A net of one seed, node 0, with a window of `window` chunks.
    fn new(window: usize) -> Net {
        let now = start();
        let (writer, swarm) = Writer::new(
            WriterOptions {
                swarm_options: options(DeliveryMode::LOW_LATENCY, window),
                key: strims_crypto::key_from_seed(&[7; 32]),
            },
            now,
        )
        .unwrap();
        let id = swarm.id().clone();
        let mut net = Net {
            now,
            id,
            writer,
            nodes: Vec::new(),
            stream: Vec::new(),
            flight: VecDeque::new(),
            mute: BTreeSet::new(),
        };
        net.push_node(swarm);
        net
    }

    fn push_node(&mut self, swarm: Swarm) -> usize {
        let mut runner = Runner::with_controller(det_rng(self.nodes.len() as u64), pull());
        let key = runner.add_swarm(swarm);
        let reader = runner.swarm(key).unwrap().reader();
        self.nodes.push(Node {
            runner,
            swarm: key,
            reader,
            read: Vec::new(),
            start: None,
            rewinding: None,
            peers: BTreeMap::new(),
            backlog: BTreeSet::new(),
        });
        let i = self.nodes.len() - 1;
        self.drain(i);
        i
    }

    /// A viewer joining now.
    fn viewer(&mut self, mode: DeliveryMode, window: usize) -> usize {
        let swarm = Swarm::new(self.id.clone(), options(mode, window)).unwrap();
        self.push_node(swarm)
    }

    /// Links nodes `a` and `b`, a channel of the swarm on each end.
    fn link(&mut self, a: usize, b: usize) {
        for (x, y) in [(a, b), (b, a)] {
            let now = self.now;
            let n = &mut self.nodes[x];
            let p = n.runner.add_peer(format!("node{y}").as_bytes(), now);
            n.peers.insert(y, p);
            n.runner
                .run_swarm(p, n.swarm, CHANNEL, CHANNEL, now)
                .unwrap();
            self.drain(x);
        }
    }

    /// Takes node `i`'s events, and reads what its reader can.
    fn drain(&mut self, i: usize) {
        let now = self.now;
        let n = &mut self.nodes[i];
        let mut readable = false;
        while let Some(ev) = n.runner.poll_event() {
            match ev {
                Event::Transmit(p) => {
                    n.backlog.insert(p);
                }
                Event::Readable(_) => readable = true,
                Event::QosWeight { .. } => {}
            }
        }
        if !readable {
            return;
        }
        if let Some(offset) = n.rewinding {
            match n.runner.rewind(n.swarm, &mut n.reader, offset, now) {
                Ok(Rewind::Done(at)) => {
                    assert_eq!(at, offset);
                    n.rewinding = None;
                    n.read.clear();
                    n.start = Some(at);
                }
                Ok(Rewind::Pending) => return,
                Err(e) => panic!("node {i}: rewind: {e:?}"),
            }
        }
        let swarm = n.runner.swarm(n.swarm).unwrap();
        let mut buf = [0u8; 4096];
        loop {
            match swarm.read(&mut n.reader, &mut buf) {
                Ok(m) => {
                    if n.start.is_none() {
                        n.start = Some(n.reader.position() - m as u64);
                    }
                    n.read.extend_from_slice(&buf[..m]);
                }
                Err(store::Error::WouldBlock) => break,
                Err(e) => panic!("node {i}: read: {e:?}"),
            }
        }
    }

    /// The seed publishes `units` more units.
    fn publish(&mut self, units: usize) {
        let from = self.stream.len();
        let data: Vec<u8> = (from..from + units * UNIT * CHUNK).map(byte).collect();
        let n = &mut self.nodes[0];
        let written = n
            .runner
            .write(n.swarm, &mut self.writer, self.now, &data)
            .unwrap();
        assert_eq!(written, data.len());
        self.stream.extend_from_slice(&data);
        self.drain(0);
    }

    /// One step: frames arrive, timers fire, and each writer with a backlog
    /// sends a frame.
    fn step(&mut self) {
        self.now += STEP;
        let now = self.now;
        while self.flight.front().is_some_and(|f| f.0 <= now) {
            let (_, from, to, body) = self.flight.pop_front().unwrap();
            let n = &mut self.nodes[to];
            if let Some(&p) = n.peers.get(&from) {
                n.runner
                    .handle_frame(p, now, FrameRead::default(), &body)
                    .unwrap();
                self.drain(to);
            }
        }
        for i in 0..self.nodes.len() {
            if self.nodes[i]
                .runner
                .poll_timeout()
                .is_some_and(|t| t <= now)
            {
                self.nodes[i].runner.handle_timeout(now);
                self.drain(i);
            }
        }
        for i in 0..self.nodes.len() {
            let peers: Vec<(usize, PeerKey)> =
                self.nodes[i].peers.iter().map(|(&j, &p)| (j, p)).collect();
            for (j, p) in peers {
                let n = &mut self.nodes[i];
                if !n.backlog.contains(&p) {
                    continue;
                }
                let mut buf = vec![0u8; FRAME_BODY];
                let len = n.runner.poll_transmit(p, now, &mut buf);
                if len == 0 || !n.runner.wants_transmit(p) {
                    n.backlog.remove(&p);
                }
                self.drain(i);
                buf.truncate(len);
                if self.mute.contains(&(i, j)) {
                    buf = without_data(&buf);
                }
                if !buf.is_empty() {
                    self.flight.push_back((now + DELAY, i, j, buf));
                }
            }
        }
    }

    /// Steps for `d`, the seed publishing a unit every [`UNIT_EVERY`] while
    /// `units` remain; returns those left.
    fn run(&mut self, d: Duration, mut units: usize) -> usize {
        let until = self.now + d;
        let mut next = self.now;
        while self.now < until {
            if units > 0 && self.now >= next {
                self.publish(1);
                units -= 1;
                next = self.now + UNIT_EVERY;
            }
            self.step();
        }
        units
    }

    /// Steps until every node in `viewers` read the stream to its end, for
    /// `d` at most.
    fn run_until_read(&mut self, viewers: &[usize], d: Duration) {
        let until = self.now + d;
        while self.now < until && !viewers.iter().all(|&v| self.read_to_end(v)) {
            self.step();
        }
    }

    fn read_to_end(&self, i: usize) -> bool {
        let n = &self.nodes[i];
        n.rewinding.is_none()
            && n.start
                .is_some_and(|s| s as usize + n.read.len() == self.stream.len())
    }

    /// Asserts node `i` read the stream from its first byte to the end, and
    /// returns the chunk it started at.
    fn assert_read(&self, i: usize) -> usize {
        let n = &self.nodes[i];
        let s = n.start.unwrap_or_else(|| panic!("node {i} read nothing")) as usize;
        assert_eq!(s % CHUNK, 0, "node {i}");
        assert_eq!(
            s + n.read.len(),
            self.stream.len(),
            "node {i} read {} bytes from {s}",
            n.read.len()
        );
        assert!(n.read == self.stream[s..], "node {i}: the bytes differ");
        s / CHUNK
    }

    /// The channel counters node `i` keeps of its channel with node `j`.
    fn stats(&self, i: usize, j: usize) -> crate::ChannelStats {
        let n = &self.nodes[i];
        n.runner.channel_stats(n.peers[&j], n.swarm).unwrap()
    }
}

/// `body` without its data payloads (those that start with DATA, INTEGRITY
/// or SIGNED_INTEGRITY, which no control payload holds).
fn without_data(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut off = 0;
    while off < body.len() {
        let (h, n) = ChannelHeader::decode(&body[off..]).unwrap();
        let end = off + n + usize::from(h.length);
        let kind = MessageType::from_u8(body[off + n]);
        if !matches!(
            kind,
            Some(MessageType::Data | MessageType::Integrity | MessageType::SignedIntegrity)
        ) {
            out.extend_from_slice(&body[off..end]);
        }
        off = end;
    }
    out
}

/// A seed's stream reaches every viewer whole, one linked only to viewers too.
#[test]
fn a_seeds_stream_reaches_every_viewer() {
    let mut net = Net::new(1024);
    let viewers: Vec<usize> = (0..3)
        .map(|_| net.viewer(DeliveryMode::MANDATORY, 1024))
        .collect();
    for (a, b) in [(0, 1), (0, 2), (1, 2), (1, 3), (2, 3)] {
        net.link(a, b);
    }
    let left = net.run(Duration::from_secs(2), 32);
    assert_eq!(left, 0);
    net.run_until_read(&viewers, Duration::from_secs(5));
    for &v in &viewers {
        assert_eq!(net.assert_read(v), 0, "node {v}");
    }
    // Node 3 has no channel with the seed: its viewers relayed it all.
    let relayed = net.stats(3, 1).inbound.chunk + net.stats(3, 2).inbound.chunk;
    assert!(relayed >= 32 * UNIT as u64, "{relayed}");
}

/// Viewers joining a running stream start where their delivery mode says.
#[test]
fn a_late_viewer_starts_by_its_delivery_mode() {
    const WINDOW: usize = 256;
    let mut net = Net::new(WINDOW);
    let early = net.viewer(DeliveryMode::MANDATORY, WINDOW);
    net.link(0, early);
    let left = net.run(Duration::from_millis(1600), 64);
    let newest = net.stream.len() / CHUNK - 1;
    let low = net.viewer(DeliveryMode::LOW_LATENCY, WINDOW);
    let best = net.viewer(DeliveryMode::BEST_EFFORT, WINDOW);
    for v in [low, best] {
        net.link(0, v);
        net.link(early, v);
    }
    let left = net.run(Duration::from_secs(3), left);
    assert_eq!(left, 0);
    net.run_until_read(&[early, low, best], Duration::from_secs(5));
    assert_eq!(net.assert_read(early), 0);
    let at_low = net.assert_read(low);
    let at_best = net.assert_read(best);
    // Each joined within a link's round trip and a unit of the newest chunk.
    assert!(
        (newest.saturating_sub(UNIT)..=newest + 2 * UNIT).contains(&at_low),
        "LOW_LATENCY from {at_low}, the newest {newest}"
    );
    let half = WINDOW / 2;
    assert!(
        (newest.saturating_sub(half + UNIT)..=newest + 2 * UNIT - half).contains(&at_best),
        "BEST_EFFORT from {at_best}, the newest {newest}"
    );
}

/// A peer that announces and stops answering costs a viewer no chunk.
#[test]
fn chunks_a_silent_peer_announced_come_from_others() {
    let mut net = Net::new(1024);
    let a = net.viewer(DeliveryMode::MANDATORY, 1024);
    let c = net.viewer(DeliveryMode::MANDATORY, 1024);
    let b = net.viewer(DeliveryMode::MANDATORY, 1024);
    for (x, y) in [(0, a), (0, c), (a, b), (c, b)] {
        net.link(x, y);
    }
    let left = net.run(Duration::from_millis(800), 32);
    assert!(
        net.stats(b, a).inbound.chunk > 0,
        "b takes chunks from a before a goes silent"
    );
    net.mute.insert((a, b));
    let left = net.run(Duration::from_secs(2), left);
    assert_eq!(left, 0);
    net.run_until_read(&[a, b, c], Duration::from_secs(5));
    for v in [a, b, c] {
        assert_eq!(net.assert_read(v), 0, "node {v}");
    }
    assert!(
        net.stats(b, a).outbound.cancel > 0,
        "b's requests to a timed out"
    );
}

/// A late viewer's rewind to the stream's start reads the backlog from peers.
#[test]
fn a_rewind_fetches_the_backlog_from_peers() {
    let mut net = Net::new(1024);
    let early = net.viewer(DeliveryMode::MANDATORY, 1024);
    net.link(0, early);
    let left = net.run(Duration::from_millis(800), 32);
    let late = net.viewer(DeliveryMode::LOW_LATENCY, 1024);
    net.link(0, late);
    net.link(early, late);
    let left = net.run(Duration::from_secs(2), left);
    assert_eq!(left, 0);
    net.run_until_read(&[early, late], Duration::from_secs(3));
    let joined = net.assert_read(late);
    assert!(joined > 0, "the late viewer read from chunk {joined}");

    let now = net.now;
    let n = &mut net.nodes[late];
    let r = n.runner.rewind(n.swarm, &mut n.reader, 0, now).unwrap();
    assert_eq!(r, Rewind::Pending);
    n.rewinding = Some(0);
    net.drain(late);
    net.run_until_read(&[late], Duration::from_secs(5));
    assert_eq!(net.assert_read(late), 0);
}

/// A channel's queued answers stop at [`ANSWER_WINDOW`], less what a CANCEL
/// takes out.
#[test]
fn answers_are_bounded_per_peer() {
    let mut net = Net::new(1024);
    let v = net.viewer(DeliveryMode::MANDATORY, 1024);
    net.link(0, v);
    let left = net.run(Duration::from_millis(1000), 16);
    assert_eq!(left, 0);
    net.run_until_read(&[v], Duration::from_secs(3));
    assert_eq!(net.assert_read(v), 0);
    net.run(Duration::from_secs(1), 0);
    let before = net.stats(0, v).outbound.chunk;

    // 200 REQUESTs of held chunks, then a CANCEL of 32 queued ones.
    let mut body = vec![0u8; 8192];
    let mut w = ChannelWriter::new(&mut body, CHANNEL);
    for c in 0..200u64 {
        w.write(&Message::Request(Request {
            bin: Bin(2 * c),
            timestamp: net.now,
        }))
        .unwrap();
    }
    let cancelled = Bin::new(5, 1);
    w.write(&Message::Cancel(Cancel { bin: cancelled }))
        .unwrap();
    let len = w.finish();
    body.truncate(len);
    let now = net.now;
    let seed = &mut net.nodes[0];
    let p = seed.peers[&v];
    seed.runner
        .handle_frame(p, now, FrameRead::default(), &body)
        .unwrap();
    net.drain(0);
    net.run(Duration::from_secs(2), 0);

    let sent = net.stats(0, v).outbound.chunk - before;
    assert_eq!(
        sent,
        (ANSWER_WINDOW - cancelled.base_length() as usize) as u64
    );
}
