// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `pull`, the reference swarm controller, which never pushes. A viewer asks,
//! a chunk per REQUEST, for the oldest missing chunk a peer announced, of the
//! peer in good standing with the fewest requests open. Requests are answered
//! in the order they came. A [`SEED`](crate::SchedulingMethod::SEED) swarm
//! announces and answers only.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use strims_base::path::PathSample;
use strims_base::time::{Duration, Time};
use strims_binmap::{Bin, Map};

use super::{
    ChannelReport, ControlError, ControlWriter, Cx, DataClass, DataError, DataFate, Frame,
    FrameMark, Heard, Incoming, Queued, Received, StoreEvent, SwarmController, Uplink,
};
use crate::codec::{
    self, Cancel, Have, Message, MessageWriter, Pong, Request, Stream, StreamClose,
};
use crate::store::{Buffer, RewindError};
use crate::{DeliveryMode, PeerKey, SchedulingMethod, Swarm, SwarmKey, peer_bin_ok};

#[cfg(test)]
mod tests;

/// The requests open with one peer in good standing, per swarm.
pub const REQUEST_WINDOW: usize = 64;

pub const REQUEST_TIMEOUT: Duration = Duration::SECOND;

/// How often a peer whose HANDSHAKE hasn't come is sent a RESTART.
pub const RESTART_INTERVAL: Duration = Duration::SECOND;

/// The answers a channel may have queued: as many as a pull requester keeps
/// open, so that one never overflows it.
pub const ANSWER_WINDOW: usize = REQUEST_WINDOW;

/// The pull controller.
#[derive(Debug, Default)]
pub struct Controller {
    peers: BTreeMap<PeerKey, PeerState>,
    swarms: BTreeMap<SwarmKey, SwarmState>,
    /// The swarms a frame changed, settled at its end.
    dirty: BTreeSet<SwarmKey>,
    /// The peer whose frame is being handled.
    sender: Option<PeerKey>,
    /// The requests made so far, which orders them (`Chan::last_ask`).
    asks: u64,
    /// The peers to ask the driver for frames of as the call ends.
    wake: BTreeSet<PeerKey>,
}

/// One peer, across its swarms.
#[derive(Debug, Default)]
struct PeerState {
    /// The swarms it runs a channel in.
    swarms: BTreeSet<SwarmKey>,
    /// Its requests to answer, in the order they came: at most
    /// [`ANSWER_WINDOW`] per channel.
    answers: VecDeque<Answer>,
    /// The answers ever queued: the next one's place.
    seq: u64,
}

/// A chunk a peer asked for.
#[derive(Clone, Copy, Debug)]
struct Answer {
    swarm: SwarmKey,
    chunk: Bin,
    /// Its place among the peer's answers (`PeerState::seq`).
    seq: u64,
}

#[derive(Debug, Default)]
struct SwarmState {
    /// The chunks the store holds, data-less ones too, in its window and
    /// backlog.
    held: Map,
    /// The newest chunk stored since the swarm came or last reset.
    newest: Option<Bin>,
    /// The open requests by chunk.
    requests: BTreeMap<Bin, Req>,
    /// The same chunks, as a map the candidates' walk skips runs of.
    asked: Map,
    channels: BTreeMap<PeerKey, Chan>,
    /// The backlog as the last pass saw it.
    backlog: Option<(Bin, Bin)>,
}

/// An open request.
#[derive(Clone, Copy, Debug)]
struct Req {
    peer: PeerKey,
    /// When it was made: it times out from here, written or not.
    at: Time,
    /// Its REQUEST was written: withdrawing it sends a CANCEL.
    sent: bool,
}

/// The one request open with a peer not in good standing.
#[derive(Clone, Copy, Debug)]
struct Probe {
    chunk: Bin,
    at: Time,
    sent: bool,
}

/// One channel: a peer in a swarm.
#[derive(Debug)]
struct Chan {
    // What goes to the peer.
    /// Our HANDSHAKE is to go.
    send_handshake: bool,
    /// A RESTART is to go.
    send_restart: bool,
    /// When the next RESTART may go, while the peer's HANDSHAKE hasn't come.
    restart_at: Time,
    /// HAVEs to send.
    haves: Map,
    /// CANCELs to send; past [`REQUEST_WINDOW`] the oldest is dropped.
    cancels: VecDeque<Bin>,
    /// Requests made and not yet written, oldest first.
    unsent: VecDeque<Bin>,
    /// Streams to decline.
    closes: BTreeSet<Stream>,
    /// The latest PING's nonce, and `PeerState::seq` as it came: its PONG
    /// waits for the answers queued before it.
    ping: Option<(u64, u64)>,
    /// This channel's answers in the peer's queue, at most [`ANSWER_WINDOW`].
    queued: usize,
    // What the peer told us.
    /// Its HANDSHAKE came, since the channel opened or the swarm reset.
    handshake: bool,
    /// Its live window in chunks, from its HANDSHAKE.
    window: u64,
    /// Its HAVEs, a window back from `newest`.
    have: Map,
    /// The chunks it holds the integrity of ([`Frame::data`]'s `known`): its
    /// HAVEs and what this channel sent it since the last reset and RESTART.
    known: Map,
    /// The newest chunk it announced.
    newest: Option<Bin>,
    /// It choked us.
    choked: bool,
    // Our requests to it.
    /// It answered since it was last found wanting.
    good: bool,
    /// Its open requests.
    open: usize,
    /// Its probe, while it isn't in good standing.
    probe: Option<Probe>,
    /// When it was last asked (`Controller::asks`).
    last_ask: u64,
    /// The pass's next candidate chunk for it, `NONE` for none.
    cand: Bin,
}

impl Chan {
    fn new(now: Time) -> Chan {
        Chan {
            send_handshake: true,
            send_restart: false,
            restart_at: now + RESTART_INTERVAL,
            haves: Map::new(),
            cancels: VecDeque::new(),
            unsent: VecDeque::new(),
            closes: BTreeSet::new(),
            ping: None,
            queued: 0,
            handshake: false,
            window: 0,
            have: Map::new(),
            known: Map::new(),
            newest: None,
            choked: false,
            good: false,
            open: 0,
            probe: None,
            last_ask: 0,
            cand: Bin::NONE,
        }
    }

    /// Whether the peer can be asked anything.
    fn askable(&self) -> bool {
        self.handshake && !self.choked
    }

    /// Whether the peer can take another request (a probe aside).
    fn has_slot(&self) -> bool {
        self.askable() && self.good && self.open < REQUEST_WINDOW
    }

    /// Whether a control message waits to go.
    fn wants_control(&self) -> bool {
        self.send_handshake
            || self.send_restart
            || !self.cancels.is_empty()
            || !self.haves.is_empty()
            || !self.unsent.is_empty()
            || self.probe.is_some_and(|p| !p.sent)
            || !self.closes.is_empty()
            || self.ping.is_some()
    }

    /// Queues a CANCEL of `chunk`.
    fn cancel(&mut self, chunk: Bin) {
        if self.cancels.len() >= REQUEST_WINDOW {
            self.cancels.pop_front();
        }
        self.cancels.push_back(chunk);
    }

    /// Takes `bin` into the peer's HAVEs: `ours` is our store's window.
    fn take_have(&mut self, bin: Bin, ours: u64) {
        let top = bin.base_right();
        if self.newest.is_none_or(|n| top > n) {
            self.newest = Some(top);
        }
        self.have.set(bin);
        self.known.set(bin);
        if let Some(n) = self.newest {
            let floor = window_floor(n, self.window.min(ours));
            self.have.reset_before(floor);
            self.known.reset_before(floor);
        }
    }

    /// Whether the peer announced chunk `c` and still holds it.
    fn holds(&self, c: Bin) -> bool {
        self.handshake && self.have.filled_at(c)
    }
}

/// The first chunk of a window of `window` chunks that ends at chunk
/// `newest`.
fn window_floor(newest: Bin, window: u64) -> Bin {
    Bin(newest
        .0
        .saturating_sub(window.saturating_sub(1).saturating_mul(2)))
}

/// What a pass reads of a swarm's store.
#[derive(Clone, Copy, Debug)]
struct View {
    seed: bool,
    ready: bool,
    next: Bin,
    window_start: Bin,
    window: u64,
    backlog: Option<(Bin, Bin)>,
}

impl View {
    fn of(swarm: &Swarm) -> View {
        let store = swarm.store();
        View {
            seed: swarm.options().scheduling_method == SchedulingMethod::SEED,
            ready: store.is_ready(),
            next: store.next(),
            window_start: store.window_start(),
            window: store.window(),
            backlog: store.backlog(),
        }
    }

    /// The first chunk the store keeps: its window's start, or its backlog's
    /// while one is open.
    fn store_from(&self) -> Bin {
        match self.backlog {
            Some((from, _)) => from.min(self.window_start),
            None => self.window_start,
        }
    }
}

/// Sets in `map` the parts of `b` that hold no data-less chunk: what may be
/// announced of it.
fn set_data_parts(map: &mut Map, store: &Buffer, b: Bin) {
    if !store.has_dataless(b) {
        map.set(b);
    } else if !b.is_base() {
        set_data_parts(map, store, b.left());
        set_data_parts(map, store, b.right());
    }
}

/// Queues HAVEs of every chunk with data in the store's window to `ch`.
fn announce_window(held: &Map, ch: &mut Chan, store: &Buffer) {
    let start = store.window_start();
    for b in held.iterate_filled() {
        if b.base_right() >= start {
            set_data_parts(&mut ch.haves, store, b);
        }
    }
    ch.haves.reset_before(start);
}

/// The first chunk from `from` to `until` (no end for `None`) that `have`
/// holds and `held` and `asked` lack; `NONE` for none.
fn first_candidate(have: &Map, held: &Map, asked: &Map, from: Bin, until: Option<Bin>) -> Bin {
    if from.is_none() {
        return Bin::NONE;
    }
    let mut b = from.base_left();
    loop {
        b = have.find_filled_after(b);
        if b.is_none() || until.is_some_and(|u| b > u) {
            return Bin::NONE;
        }
        let e = held.find_empty_after(b);
        let e = if e == b { asked.find_empty_after(b) } else { e };
        if e == b {
            return b;
        }
        if e.is_none() {
            return Bin::NONE;
        }
        b = e;
    }
}

/// Where the first read position goes, by the swarm's delivery mode, once
/// chunk `newest` is stored, in a store of `window` chunks.
fn first_position(mode: DeliveryMode, newest: Bin, window: u64) -> Bin {
    match mode {
        DeliveryMode::MANDATORY => Bin(0),
        DeliveryMode::BEST_EFFORT => {
            Bin((newest.0 / 2).saturating_sub(window / 2).saturating_mul(2))
        }
        _ => newest,
    }
}

impl SwarmState {
    /// Removes the request of `c`, if any: its channel's slot frees, and a
    /// REQUEST written is followed by a CANCEL where `cancel`.
    fn withdraw(&mut self, c: Bin, cancel: bool, wake: &mut BTreeSet<PeerKey>) {
        let Some(r) = self.requests.remove(&c) else {
            return;
        };
        self.asked.reset(c);
        if let Some(ch) = self.channels.get_mut(&r.peer) {
            ch.open = ch.open.saturating_sub(1);
            if !r.sent {
                ch.unsent.retain(|&x| x != c);
            } else if cancel {
                ch.cancel(c);
                wake.insert(r.peer);
            }
        }
    }

    /// `peer` announced `bin`: withdraws, with a CANCEL, up to `peer`'s free
    /// slots of its chunks' requests open with a peer over one busier.
    fn migrate(&mut self, peer: PeerKey, bin: Bin, wake: &mut BTreeSet<PeerKey>) {
        let Some(mut open) = self
            .channels
            .get(&peer)
            .filter(|ch| ch.has_slot())
            .map(|ch| ch.open)
        else {
            return;
        };
        let (l, r) = bin.base();
        let mut at = l;
        while open < REQUEST_WINDOW
            && at <= r
            && let Some(c) = self
                .requests
                .range(at..=r)
                .find(|(_, q)| {
                    q.peer != peer && self.channels.get(&q.peer).is_none_or(|o| o.open > open + 1)
                })
                .map(|(&c, _)| c)
        {
            self.withdraw(c, true, wake);
            open += 1;
            at = c + 2;
        }
    }

    /// Withdraws the requests open with `peer` of chunks from `from` to
    /// `to`, and says whether there were any.
    fn withdraw_peer(
        &mut self,
        peer: PeerKey,
        from: Bin,
        to: Bin,
        cancel: bool,
        wake: &mut BTreeSet<PeerKey>,
    ) -> bool {
        let mut any = false;
        let mut at = from;
        while at <= to
            && let Some(c) = self
                .requests
                .range(at..=to)
                .find(|(_, r)| r.peer == peer)
                .map(|(&c, _)| c)
        {
            self.withdraw(c, cancel, wake);
            any = true;
            at = c + 2;
        }
        any
    }

    /// The peer was found wanting: it loses good standing, and its requests
    /// go to other peers.
    fn demote(&mut self, peer: PeerKey, wake: &mut BTreeSet<PeerKey>) {
        if let Some(ch) = self.channels.get_mut(&peer) {
            ch.good = false;
        }
        self.withdraw_peer(peer, Bin(0), Bin::ALL, true, wake);
    }

    /// The peer's DATA brought `bin`: the requests and the probe it answers
    /// are done, and an answer puts the peer in good standing.
    fn answered(&mut self, peer: PeerKey, bin: Bin, wake: &mut BTreeSet<PeerKey>) {
        let (l, r) = bin.base();
        let mut any = self.withdraw_peer(peer, l, r, false, wake);
        if let Some(ch) = self.channels.get_mut(&peer) {
            if ch.probe.is_some_and(|p| bin.contains(p.chunk)) {
                ch.probe = None;
                any = true;
            }
            if any {
                ch.good = true;
            }
        }
    }

    /// The store reset: every channel starts over.
    fn reset(&mut self, now: Time) {
        self.held = Map::new();
        self.newest = None;
        self.requests.clear();
        self.asked = Map::new();
        self.backlog = None;
        for ch in self.channels.values_mut() {
            *ch = Chan {
                last_ask: ch.last_ask,
                ping: ch.ping,
                ..Chan::new(now)
            };
        }
    }

    /// Asks for chunks of `range` per channel, oldest first, each of the
    /// holder in good standing with the fewest requests open.
    fn assign(
        &mut self,
        now: Time,
        asks: &mut u64,
        wake: &mut BTreeSet<PeerKey>,
        range: impl Fn(&Chan) -> Option<(Bin, Option<Bin>)>,
    ) {
        let SwarmState {
            held,
            requests,
            asked,
            channels,
            ..
        } = self;
        let cand = |ch: &Chan, held: &Map, asked: &Map| match range(ch) {
            Some((from, until)) if ch.has_slot() => {
                first_candidate(&ch.have, held, asked, from, until)
            }
            _ => Bin::NONE,
        };
        for ch in channels.values_mut() {
            ch.cand = cand(ch, held, asked);
        }
        loop {
            let c = channels
                .values()
                .map(|ch| ch.cand)
                .min()
                .unwrap_or(Bin::NONE);
            if c.is_none() {
                return;
            }
            let pick = channels
                .iter()
                .filter(|(_, ch)| ch.cand == c)
                .min_by_key(|(k, ch)| (ch.open, ch.last_ask, **k))
                .map(|(k, _)| *k);
            if let Some(peer) = pick
                && let Some(ch) = channels.get_mut(&peer)
            {
                requests.insert(
                    c,
                    Req {
                        peer,
                        at: now,
                        sent: false,
                    },
                );
                asked.set(c);
                *asks += 1;
                ch.open += 1;
                ch.unsent.push_back(c);
                ch.last_ask = *asks;
                wake.insert(peer);
            }
            for ch in channels.values_mut().filter(|ch| ch.cand == c) {
                ch.cand = cand(ch, held, asked);
            }
        }
    }

    /// Probes each askable peer without good standing or a probe out: the
    /// oldest chunk from `from` it announced and we lack, or its newest.
    fn probe(&mut self, now: Time, from: Option<Bin>, wake: &mut BTreeSet<PeerKey>) {
        let SwarmState { held, channels, .. } = self;
        let none = Map::new();
        for (&peer, ch) in channels.iter_mut() {
            if ch.good || !ch.askable() || ch.probe.is_some() {
                continue;
            }
            let c = match from {
                Some(from) => first_candidate(&ch.have, held, &none, from, None),
                None => ch
                    .newest
                    .filter(|&n| !held.filled_at(n))
                    .unwrap_or(Bin::NONE),
            };
            if c.is_none() {
                continue;
            }
            ch.probe = Some(Probe {
                chunk: c,
                at: now,
                sent: false,
            });
            wake.insert(peer);
        }
    }

    /// One pass: the requests of chunks the store no longer keeps withdrawn,
    /// then requests and probes made.
    fn pass(&mut self, now: Time, v: &View, asks: &mut u64, wake: &mut BTreeSet<PeerKey>) {
        if v.seed {
            return;
        }
        let floor = v.store_from();
        while let Some((&c, _)) = self.requests.first_key_value()
            && c < floor
        {
            self.withdraw(c, true, wake);
        }
        if !v.ready {
            self.assign(now, asks, wake, |ch| ch.newest.map(|n| (n, Some(n))));
            self.probe(now, None, wake);
            return;
        }
        if v.next.is_none() {
            return;
        }
        let live = v.next.max(v.window_start);
        let from = v.backlog.map_or(live, |(f, _)| f.min(live));
        self.assign(now, asks, wake, |_| Some((from, None)));
        self.probe(now, Some(from), wake);
    }
}

/// Writes what waits to go on `ch` as one control payload, our HANDSHAKE
/// first; stops at the first message that doesn't fit.
fn write_control(
    peer: PeerKey,
    ch: &mut Chan,
    requests: &mut BTreeMap<Bin, Req>,
    pong: Option<u64>,
    swarm: &Swarm,
    w: &mut ControlWriter<'_>,
    now: Time,
) -> Result<(), codec::Error> {
    if ch.send_handshake {
        let h = swarm.handshake_options();
        w.write(&Message::Handshake(h.handshake()))?;
        ch.send_handshake = false;
    }
    if ch.send_restart {
        w.write(&Message::Restart)?;
        ch.send_restart = false;
    }
    while let Some(&bin) = ch.cancels.front() {
        w.write(&Message::Cancel(Cancel { bin }))?;
        ch.cancels.pop_front();
    }
    ch.haves.reset_before(swarm.store().window_start());
    loop {
        let bin = ch.haves.find_filled();
        if bin.is_none() {
            break;
        }
        if !ch.have.filled_at(bin) {
            w.write(&Message::Have(Have { bin }))?;
        }
        ch.haves.reset(bin);
    }
    while let Some(&bin) = ch.unsent.front() {
        w.write(&Message::Request(Request {
            bin,
            timestamp: now,
        }))?;
        ch.unsent.pop_front();
        if let Some(r) = requests.get_mut(&bin)
            && r.peer == peer
        {
            r.sent = true;
        }
    }
    if let Some(p) = &mut ch.probe
        && !p.sent
    {
        w.write(&Message::Request(Request {
            bin: p.chunk,
            timestamp: now,
        }))?;
        p.sent = true;
    }
    while let Some(&stream) = ch.closes.first() {
        w.write(&Message::StreamClose(StreamClose { stream }))?;
        ch.closes.remove(&stream);
    }
    if let Some(nonce) = pong {
        w.write(&Message::Pong(Pong { nonce, delay: 0 }))?;
        ch.ping = None;
    }
    Ok(())
}

impl Controller {
    /// A controller with no peers or swarms.
    pub fn new() -> Controller {
        Controller::default()
    }

    /// Asks the driver for frames of every peer something was queued for.
    fn flush_wake(&mut self, cx: &mut Cx<'_>) {
        while let Some(peer) = self.wake.pop_first() {
            cx.transmit(peer);
        }
    }

    /// Settles a swarm after what changed it: the backlog's end, the first
    /// read position, then a pass.
    fn settle(&mut self, cx: &mut Cx<'_>, sk: SwarmKey) {
        let now = cx.now();
        let Some(swarm) = cx.swarm(sk) else {
            return;
        };
        let Some(sw) = self.swarms.get_mut(&sk) else {
            return;
        };
        let mut v = View::of(swarm);
        if let Some((f, _)) = sw.backlog
            && v.backlog.is_none()
            && v.window_start <= f
        {
            // A backlog that completed moved the window back over it.
            let store = swarm.store();
            for (&peer, ch) in sw.channels.iter_mut().filter(|(_, ch)| ch.handshake) {
                announce_window(&sw.held, ch, store);
                self.wake.insert(peer);
            }
        }
        sw.backlog = v.backlog;
        sw.held.reset_before(v.store_from());
        let offset = match sw.newest {
            Some(n) if !v.ready => Some(first_position(swarm.options().delivery_mode, n, v.window)),
            _ => None,
        };
        if let Some(b) = offset {
            cx.set_offset(sk, b);
            let Some(swarm) = cx.swarm(sk) else {
                return;
            };
            v = View::of(swarm);
        }
        if let Some(sw) = self.swarms.get_mut(&sk) {
            sw.pass(now, &v, &mut self.asks, &mut self.wake);
        }
        self.flush_wake(cx);
    }

    /// The tick's work on one swarm: RESTARTs due, requests and probes timed
    /// out, and a backlog no peer can complete closed.
    fn tick_swarm(&mut self, cx: &mut Cx<'_>, sk: SwarmKey) {
        let now = cx.now();
        let Some(swarm) = cx.swarm(sk) else {
            return;
        };
        let backlog = swarm.store().backlog();
        let Some(sw) = self.swarms.get_mut(&sk) else {
            return;
        };
        let wake = &mut self.wake;
        for (&peer, ch) in sw.channels.iter_mut() {
            if !ch.handshake && now >= ch.restart_at {
                ch.send_restart = true;
                ch.restart_at = now + RESTART_INTERVAL;
                wake.insert(peer);
            }
            if let Some(p) = ch.probe
                && now - p.at >= REQUEST_TIMEOUT
            {
                if p.sent {
                    ch.cancel(p.chunk);
                    wake.insert(peer);
                }
                ch.probe = None;
            }
        }
        while let Some(peer) = sw
            .requests
            .values()
            .find(|r| now - r.at >= REQUEST_TIMEOUT)
            .map(|r| r.peer)
        {
            sw.demote(peer, wake);
        }
        if let Some((f, t)) = backlog {
            let m = sw.held.find_empty_after(f);
            if !m.is_none()
                && m < t
                && !sw.requests.contains_key(&m)
                && !sw.channels.values().any(|ch| ch.holds(m))
            {
                cx.close_backlog(sk);
            }
        }
    }
}

impl SwarmController for Controller {
    fn peer_added(&mut self, _cx: &mut Cx<'_>, peer: PeerKey) {
        self.peers.insert(peer, PeerState::default());
    }

    fn peer_removed(&mut self, _cx: &mut Cx<'_>, peer: PeerKey) {
        self.peers.remove(&peer);
        self.wake.remove(&peer);
    }

    fn swarm_added(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey) {
        let mut sw = SwarmState::default();
        if let Some(s) = cx.swarm(swarm) {
            let store = s.store();
            if store.is_ready() && !store.is_empty() {
                sw.held = store.bins();
                sw.held.reset_before(store.window_start());
                let last = sw.held.find_last_filled();
                sw.newest = (!last.is_none()).then_some(last);
            }
        }
        self.swarms.insert(swarm, sw);
    }

    fn pushes(&self, _swarm: SwarmKey) -> bool {
        false
    }

    fn swarm_removed(&mut self, _cx: &mut Cx<'_>, swarm: SwarmKey) {
        self.swarms.remove(&swarm);
        self.dirty.remove(&swarm);
    }

    fn channel_opened(&mut self, cx: &mut Cx<'_>, peer: PeerKey, swarm: SwarmKey) {
        let now = cx.now();
        if let Some(sw) = self.swarms.get_mut(&swarm) {
            sw.channels.insert(peer, Chan::new(now));
        }
        if let Some(p) = self.peers.get_mut(&peer) {
            p.swarms.insert(swarm);
        }
        cx.transmit(peer);
    }

    fn channel_closed(&mut self, cx: &mut Cx<'_>, peer: PeerKey, swarm: SwarmKey) {
        if let Some(sw) = self.swarms.get_mut(&swarm) {
            sw.withdraw_peer(peer, Bin(0), Bin::ALL, false, &mut self.wake);
            sw.channels.remove(&peer);
        }
        if let Some(p) = self.peers.get_mut(&peer) {
            p.swarms.remove(&swarm);
            p.answers.retain(|a| a.swarm != swarm);
        }
        self.wake.remove(&peer);
        self.settle(cx, swarm);
    }

    fn uplink(&mut self, _cx: &mut Cx<'_>, _up: Option<&Uplink>) {}

    fn payload_begins(
        &mut self,
        _cx: &mut Cx<'_>,
        peer: PeerKey,
        _swarm: SwarmKey,
        _frame: Option<FrameMark>,
    ) {
        self.sender = Some(peer);
    }

    fn message(
        &mut self,
        cx: &mut Cx<'_>,
        peer: PeerKey,
        sk: SwarmKey,
        msg: Incoming<'_>,
    ) -> Result<Heard, ControlError> {
        let Some(swarm) = cx.swarm(sk) else {
            return Ok(Heard::Taken);
        };
        let store = swarm.store();
        let window = store.window();
        let streams = swarm.options().stream_count;
        let stream_ok = |s: Stream| {
            if usize::from(s) < streams {
                Ok(())
            } else {
                Err(ControlError::InvalidStream(s))
            }
        };
        let Controller {
            peers,
            swarms,
            dirty,
            wake,
            ..
        } = self;
        let Some(sw) = swarms.get_mut(&sk) else {
            return Ok(Heard::Taken);
        };
        let Some(ch) = sw.channels.get_mut(&peer) else {
            return Ok(Heard::Taken);
        };
        let heard = match msg {
            Incoming::Handshake { live_window } => {
                ch.handshake = true;
                ch.window = u64::from(live_window);
                announce_window(&sw.held, ch, store);
                wake.insert(peer);
                dirty.insert(sk);
                Heard::Taken
            }
            Incoming::Restart => {
                ch.send_handshake = true;
                ch.known = ch.have.clone();
                if ch.handshake {
                    announce_window(&sw.held, ch, store);
                }
                if let Some(p) = &mut ch.probe {
                    p.sent = false;
                }
                wake.insert(peer);
                sw.withdraw_peer(peer, Bin(0), Bin::ALL, false, wake);
                dirty.insert(sk);
                Heard::Taken
            }
            Incoming::Data(d) => match d.fate {
                DataFate::Stored { .. } => {
                    sw.answered(peer, d.bin, wake);
                    dirty.insert(sk);
                    Heard::Taken
                }
                _ if !peer_bin_ok(d.bin, window) => Heard::Refused,
                DataFate::Stale => {
                    sw.answered(peer, d.bin, wake);
                    dirty.insert(sk);
                    Heard::Taken
                }
                DataFate::Invalid => {
                    if ch.probe.is_some_and(|p| d.bin.contains(p.chunk)) {
                        ch.probe = None;
                    }
                    sw.demote(peer, wake);
                    dirty.insert(sk);
                    Heard::Taken
                }
            },
            Incoming::Have(bin) => {
                if !peer_bin_ok(bin, window) {
                    Heard::Refused
                } else {
                    if ch.handshake {
                        ch.take_have(bin, window);
                        sw.migrate(peer, bin, wake);
                        dirty.insert(sk);
                    }
                    Heard::Taken
                }
            }
            Incoming::Request(bin) => {
                if !peer_bin_ok(bin, window) {
                    Heard::Refused
                } else {
                    if ch.handshake
                        && let Some(ps) = peers.get_mut(&peer)
                    {
                        let (mut c, r) = bin.base();
                        while c <= r && ch.queued < ANSWER_WINDOW {
                            if store.contains(c) && !store.has_dataless(c) {
                                ps.answers.push_back(Answer {
                                    swarm: sk,
                                    chunk: c,
                                    seq: ps.seq,
                                });
                                ps.seq += 1;
                                ch.queued += 1;
                                wake.insert(peer);
                            }
                            c += 2;
                        }
                    }
                    Heard::Taken
                }
            }
            Incoming::Cancel(bin) => {
                if !peer_bin_ok(bin, window) {
                    Heard::Refused
                } else {
                    if let Some(ps) = peers.get_mut(&peer) {
                        let before = ps.answers.len();
                        ps.answers
                            .retain(|a| a.swarm != sk || !bin.contains(a.chunk));
                        let gone = before - ps.answers.len();
                        ch.queued = ch.queued.saturating_sub(gone);
                    }
                    Heard::Taken
                }
            }
            Incoming::Choke => {
                ch.choked = true;
                sw.withdraw_peer(peer, Bin(0), Bin::ALL, false, wake);
                dirty.insert(sk);
                Heard::Taken
            }
            Incoming::Unchoke => {
                ch.choked = false;
                dirty.insert(sk);
                Heard::Taken
            }
            Incoming::Ping(nonce) => {
                let seq = peers.get(&peer).map_or(0, |p| p.seq);
                ch.ping = Some((nonce, seq));
                wake.insert(peer);
                Heard::Taken
            }
            Incoming::Pong(_) => Heard::Refused,
            Incoming::StreamRequest { stream, .. } => {
                stream_ok(stream)?;
                ch.closes.insert(stream);
                wake.insert(peer);
                Heard::Taken
            }
            Incoming::StreamCancel(stream) | Incoming::StreamClose(stream) => {
                stream_ok(stream)?;
                Heard::Taken
            }
            Incoming::StreamOpen { stream, .. } => {
                stream_ok(stream)?;
                Heard::Refused
            }
            Incoming::Announce(_) | Incoming::HavePace(_) => Heard::Taken,
            Incoming::PushRead(_) => Heard::Refused,
        };
        self.flush_wake(cx);
        Ok(heard)
    }

    fn frame_end(&mut self, cx: &mut Cx<'_>, _peer: PeerKey, _whole: bool) {
        self.sender = None;
        while let Some(sk) = self.dirty.pop_first() {
            self.settle(cx, sk);
        }
    }

    fn stored(&mut self, cx: &mut Cx<'_>, sk: SwarmKey, ev: StoreEvent) {
        let now = cx.now();
        let Controller {
            peers,
            swarms,
            dirty,
            sender,
            wake,
            ..
        } = self;
        let Some(sw) = swarms.get_mut(&sk) else {
            return;
        };
        match ev {
            StoreEvent::Reset => {
                sw.reset(now);
                for &peer in sw.channels.keys() {
                    wake.insert(peer);
                    if let Some(p) = peers.get_mut(&peer) {
                        p.answers.retain(|a| a.swarm != sk);
                    }
                }
            }
            StoreEvent::Stored(bin) => {
                let Some(swarm) = cx.swarm(sk) else {
                    return;
                };
                let v = View::of(swarm);
                let store = swarm.store();
                sw.held.set(bin);
                sw.held.reset_before(v.store_from());
                let top = bin.base_right();
                if sw.newest.is_none_or(|n| top > n) {
                    sw.newest = Some(top);
                }
                if top >= v.window_start {
                    for (&peer, ch) in sw.channels.iter_mut().filter(|(_, ch)| ch.handshake) {
                        set_data_parts(&mut ch.haves, store, bin);
                        ch.haves.reset_before(v.window_start);
                        wake.insert(peer);
                    }
                }
                // The sender's requests of these chunks are answered; the
                // other peers' are withdrawn.
                if let Some(p) = *sender {
                    sw.answered(p, bin, wake);
                }
                let (l, r) = bin.base();
                let mut at = l;
                while at <= r
                    && let Some(c) = sw.requests.range(at..=r).next().map(|(&c, _)| c)
                {
                    sw.withdraw(c, true, wake);
                    at = c + 2;
                }
                dirty.insert(sk);
            }
        }
        self.flush_wake(cx);
    }

    fn publish_end(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey) {
        self.dirty.remove(&swarm);
        self.settle(cx, swarm);
    }

    fn path_sample(&mut self, _cx: &mut Cx<'_>, _peer: PeerKey, _sample: &PathSample) {}

    fn rewind(&mut self, cx: &mut Cx<'_>, sk: SwarmKey, chunk: Bin) -> Result<(), RewindError> {
        let swarm = cx.swarm(sk).ok_or(RewindError::Unavailable)?;
        let sw = self.swarms.get(&sk).ok_or(RewindError::Unavailable)?;
        let from = swarm.unit_start(chunk);
        let store = swarm.store();
        if store.backlog().is_some_and(|(f, _)| f <= from) {
            return Ok(());
        }
        let tail = store.tail();
        let mut c = from;
        loop {
            c = sw.held.find_empty_after(c);
            if c.is_none() || tail.is_none() || c >= tail {
                break;
            }
            if !sw.channels.values().any(|ch| ch.holds(c)) {
                return Err(RewindError::Unavailable);
            }
            c += 2;
        }
        cx.open_backlog(sk, from)?;
        self.settle(cx, sk);
        Ok(())
    }

    fn cancel_rewind(&mut self, cx: &mut Cx<'_>, sk: SwarmKey) {
        cx.close_backlog(sk);
        self.settle(cx, sk);
    }

    fn timeout(&mut self, _cx: &mut Cx<'_>) {}

    fn tick(&mut self, cx: &mut Cx<'_>) {
        let keys: Vec<SwarmKey> = self.swarms.keys().copied().collect();
        for sk in keys {
            self.tick_swarm(cx, sk);
            self.dirty.remove(&sk);
            self.settle(cx, sk);
        }
    }

    fn poll_timeout(&self) -> Option<Time> {
        None
    }

    fn wants_write(&self, peer: PeerKey) -> bool {
        let Some(ps) = self.peers.get(&peer) else {
            return false;
        };
        !ps.answers.is_empty()
            || ps.swarms.iter().any(|sk| {
                self.swarms
                    .get(sk)
                    .and_then(|sw| sw.channels.get(&peer))
                    .is_some_and(Chan::wants_control)
            })
    }

    fn write(&mut self, frame: &mut Frame<'_, '_>) {
        let peer = frame.peer();
        let now = frame.now();
        let Controller { peers, swarms, .. } = self;
        let Some(ps) = peers.get_mut(&peer) else {
            return;
        };
        for sk in &ps.swarms {
            let Some(SwarmState {
                channels, requests, ..
            }) = swarms.get_mut(sk)
            else {
                continue;
            };
            let Some(ch) = channels.get_mut(&peer) else {
                continue;
            };
            if !ch.wants_control() {
                continue;
            }
            let pong = ch
                .ping
                .filter(|&(_, seq)| ps.answers.front().is_none_or(|a| a.seq >= seq))
                .map(|(nonce, _)| nonce);
            let p = frame.payload(*sk, |swarm, w| {
                write_control(peer, ch, requests, pong, swarm, w, now)
            });
            if p.full {
                return;
            }
        }
        while let Some(a) = ps.answers.front().copied() {
            let start = frame.cx().swarm(a.swarm).map(|s| s.store().window_start());
            if let Some(ch) = swarms
                .get_mut(&a.swarm)
                .and_then(|sw| sw.channels.get_mut(&peer))
            {
                match frame.data(a.swarm, a.chunk, &ch.known, DataClass::Answer) {
                    Ok(_) => {
                        ch.known.set(a.chunk);
                        if let Some(s) = start {
                            ch.known.reset_before(s);
                        }
                    }
                    // The next frame has room for it.
                    Err(DataError::Full) if !frame.is_empty() => return,
                    Err(_) => {}
                }
                ch.queued = ch.queued.saturating_sub(1);
            }
            ps.answers.pop_front();
        }
    }

    fn queued(&mut self, _now: Time, report: &mut dyn FnMut(PeerKey, Queued)) {
        for (&peer, ps) in &self.peers {
            let any = !ps.answers.is_empty();
            report(
                peer,
                Queued {
                    any,
                    sendable: any,
                    pushes: false,
                },
            );
        }
    }

    fn received(&self, peer: PeerKey, swarm: SwarmKey, chunk: Bin) -> Received {
        let sw = self.swarms.get(&swarm);
        let requested = sw
            .and_then(|sw| sw.requests.get(&chunk))
            .is_some_and(|r| r.peer == peer)
            || sw
                .and_then(|sw| sw.channels.get(&peer))
                .and_then(|ch| ch.probe)
                .is_some_and(|p| p.chunk == chunk);
        Received {
            requested,
            subscribed: false,
        }
    }

    fn channel_report(&self, peer: PeerKey, swarm: SwarmKey) -> ChannelReport {
        let queued = self
            .swarms
            .get(&swarm)
            .and_then(|sw| sw.channels.get(&peer))
            .map_or(0, |ch| ch.queued);
        ChannelReport {
            queued_answer: queued as u64,
            ..ChannelReport::default()
        }
    }
}
