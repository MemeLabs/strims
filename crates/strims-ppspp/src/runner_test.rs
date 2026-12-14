// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Runner tests: two runners wired back to back with instant delivery.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use crate::PushMode;
use crate::candidate_meter::input::Delivered;
use crate::candidate_meter::registry;
use crate::codec::{ChannelWriter, Have, MessageWriter, Ping, PushRead, PushReadUnit};
use crate::meter_log::{
    CapacityParts, METER_LOG_CAP, MeterLinkKind, MeterReading, MeterReplay, MeterTick,
};
use crate::push_read::ReadUnit;
use crate::swarm_controller::legacy::answer_gate::BLOCKED_SPAN;
use crate::swarm_controller::legacy::scheduler::PeerPriority;
use crate::swarm_controller::legacy::scheduler_peer::push::PushStats;
use crate::upload_meter::{CARRIED, CapacityReading, RETURN_AFTER};
use crate::{SwarmId, SwarmOptions, WriterOptions, store};
use strims_base::rng::det_rng;

const MTU: usize = 16 * 1024 - 4;
const MUNRO: usize = 64 * 1024;

fn t(ms: i64) -> Time {
    Time::from_unix_millis(1_700_000_000_000 + ms)
}

fn byte(o: u64) -> u8 {
    (o.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as u8
}

fn options() -> SwarmOptions {
    SwarmOptions {
        live_window: 1 << 10,
        ..Default::default()
    }
}

struct Node {
    runner: Runner,
    swarm: SwarmKey,
    peer: PeerKey,
    reader: store::BufferReader,
}

struct Pair {
    seed: Node,
    leech: Node,
    writer: Writer,
    now: Time,
    written: u64,
    /// Every frame sent, in order.
    frames: Vec<Vec<u8>>,
    /// The frames the seed sent the leech, in order.
    to_leech: Vec<Vec<u8>>,
    /// A frame's first byte comes this long before the read that completes
    /// it.
    split: Duration,
}

impl Pair {
    fn new(leech_options: SwarmOptions) -> Pair {
        Pair::with(options(), leech_options)
    }

    fn with(seed_options: SwarmOptions, leech_options: SwarmOptions) -> Pair {
        Pair::built(seed_options, leech_options, |_| {})
    }

    /// [`Pair::with`], each runner `set` up before anything is added to it.
    fn built(
        seed_options: SwarmOptions,
        leech_options: SwarmOptions,
        set: impl Fn(&mut Runner),
    ) -> Pair {
        Pair::made(
            SwarmControllerKind::LEGACY,
            seed_options,
            leech_options,
            set,
        )
    }

    /// [`Pair::new`] with runners under the controller `kind`.
    fn under(kind: SwarmControllerKind, leech_options: SwarmOptions) -> Pair {
        Pair::made(kind, options(), leech_options, |_| {})
    }

    /// [`Pair::built`] with runners under the controller `kind`.
    fn made(
        kind: SwarmControllerKind,
        seed_options: SwarmOptions,
        leech_options: SwarmOptions,
        set: impl Fn(&mut Runner),
    ) -> Pair {
        let key = strims_crypto::key_from_seed(&[4; 32]);
        let (writer, swarm) = Writer::new(
            WriterOptions {
                swarm_options: seed_options,
                key: key.clone(),
            },
            t(0),
        )
        .unwrap();
        let mut seed = Runner::with_controller(det_rng(1), kind);
        set(&mut seed);
        let seed_reader = swarm.reader();
        let ss = seed.add_swarm(swarm);
        let sp = seed.add_peer(b"leech", t(0));
        seed.run_swarm(sp, ss, 1, 2, t(0)).unwrap();

        let swarm = Swarm::new(SwarmId::new(&key.public), leech_options).unwrap();
        let reader = swarm.reader();
        let mut leech = Runner::with_controller(det_rng(2), kind);
        set(&mut leech);
        let ls = leech.add_swarm(swarm);
        let lp = leech.add_peer(b"seed", t(0));
        leech.run_swarm(lp, ls, 2, 1, t(0)).unwrap();
        Pair {
            seed: Node {
                runner: seed,
                swarm: ss,
                peer: sp,
                reader: seed_reader,
            },
            leech: Node {
                runner: leech,
                swarm: ls,
                peer: lp,
                reader,
            },
            writer,
            now: t(0),
            written: 0,
            frames: Vec::new(),
            to_leech: Vec::new(),
            split: Duration::ZERO,
        }
    }

    fn pump(&mut self) -> Result<(), RunnerError> {
        let mut buf = vec![0u8; MTU];
        loop {
            let mut moved = false;
            for (from, to) in [(0, 1), (1, 0)] {
                let (a, b) = if from == 0 {
                    (&mut self.seed, &mut self.leech)
                } else {
                    (&mut self.leech, &mut self.seed)
                };
                while a.runner.wants_transmit(a.peer) {
                    let n = a.runner.poll_transmit(a.peer, self.now, &mut buf);
                    if n == 0 {
                        break;
                    }
                    moved = true;
                    self.frames.push(buf[..n].to_vec());
                    if from == 0 {
                        self.to_leech.push(buf[..n].to_vec());
                    }
                    let at = self.now.unix_nanos();
                    let read = FrameRead {
                        started: Some(Stamp::from_nanos(at - self.split.as_nanos())),
                        read: Some(Stamp::from_nanos(at)),
                        len: 4 + n,
                    };
                    b.runner.handle_frame(b.peer, self.now, read, &buf[..n])?;
                }
                let _ = to;
            }
            if !moved {
                return Ok(());
            }
        }
    }

    fn tick(&mut self, ms: i64) {
        self.now += Duration::from_millis(ms);
        self.seed.runner.handle_timeout(self.now);
        self.leech.runner.handle_timeout(self.now);
        self.pump().unwrap();
    }

    fn write(&mut self, munros: usize) {
        for _ in 0..munros {
            let data: Vec<u8> = (self.written..self.written + MUNRO as u64)
                .map(byte)
                .collect();
            self.seed
                .runner
                .write(self.seed.swarm, &mut self.writer, self.now, &data)
                .unwrap();
            self.written += MUNRO as u64;
        }
    }

    /// Reads what the leech has; returns (start, bytes) of this read run.
    fn read(&mut self) -> Result<Vec<u8>, store::Error> {
        let n = &mut self.leech;
        let swarm = n.runner.swarm(n.swarm).unwrap();
        let mut out = vec![];
        let mut buf = vec![0u8; MUNRO];
        loop {
            match swarm.read(&mut n.reader, &mut buf) {
                Ok(k) => out.extend_from_slice(&buf[..k]),
                Err(store::Error::WouldBlock) => return Ok(out),
                Err(e) => return Err(e),
            }
        }
    }
}

/// The legacy controller, every runner's by default.
const LEGACY: SwarmControllerKind = SwarmControllerKind::LEGACY;

/// The stream goes from the seed to the leech byte for byte, once each has
/// the other's handshake, and each peer's metrics count what moved.
fn transfer(kind: SwarmControllerKind) {
    let mut p = Pair::under(kind, options());
    p.tick(100);
    let cs = p.leech.runner.channel_stats(p.leech.peer, p.leech.swarm);
    assert!(cs.unwrap().inbound.handshake > 0);
    if let Some(legacy) = p.leech.runner.legacy() {
        let s = legacy.channel_stats(p.leech.peer, p.leech.swarm).unwrap();
        assert!(s.handshake_received);
    }
    for _ in 0..20 {
        p.write(1);
        for _ in 0..5 {
            p.tick(50);
        }
    }
    let swarm = p.leech.runner.swarm(p.leech.swarm).unwrap();
    let start = p.leech.reader.offset(swarm.store()).unwrap();
    let got = p.read().unwrap();
    assert_eq!(start + got.len() as u64, p.written);
    assert!(
        got.iter()
            .enumerate()
            .all(|(i, &b)| b == byte(start + i as u64))
    );

    let m = p.leech.runner.peer_metrics(p.leech.peer, p.now).unwrap();
    assert!(m.metrics.read.count >= got.len() as u64);
    assert_eq!(m.swarms.len(), 1);
    let m = p.seed.runner.peer_metrics(p.seed.peer, p.now).unwrap();
    assert!(m.metrics.write.count >= got.len() as u64);
    // The seed's reader is unused; it would start at the seed's tail.
    let _ = p.seed.reader;
}

#[test]
fn transfer_between_runners() {
    transfer(LEGACY);
}

/// What one runner's channel counts as sent the other counts as read, and
/// both add up to the frames; a closed channel's counts stay in the totals.
fn channel_bytes(kind: SwarmControllerKind) {
    let mut p = Pair::under(kind, options());
    for _ in 0..10 {
        p.write(1);
        for _ in 0..5 {
            p.tick(50);
        }
    }
    let seed = p.seed.runner.channel_totals();
    let leech = p.leech.runner.channel_totals();
    let sent: usize = p.frames.iter().map(Vec::len).sum();
    assert_eq!(
        seed.outbound.wire_bytes() + leech.outbound.wire_bytes(),
        sent as u64
    );
    // What one sends the other reads; only the reader knows what was new.
    let read = |m: ChannelMetrics| ChannelMetrics { new_bytes: 0, ..m };
    assert_eq!(read(leech.inbound), seed.outbound);
    assert_eq!(read(seed.inbound), leech.outbound);
    let m = leech.inbound;
    assert!(m.data_header_bytes > 0 && m.signed_integrity_bytes > 0 && m.have_bytes > 0);
    assert!(m.new_bytes > 0 && m.new_bytes <= m.data_bytes);

    // A closed channel's counters stay in the totals.
    p.leech.runner.stop_swarm(p.leech.peer, p.leech.swarm);
    assert!(
        p.leech
            .runner
            .channel_stats(p.leech.peer, p.leech.swarm)
            .is_none()
    );
    assert_eq!(p.leech.runner.channel_totals(), leech);
}

#[test]
fn channel_bytes_add_up_to_the_frames() {
    channel_bytes(LEGACY);
}

/// A swarm's upload counts the data its channels wrote, within the frames
/// sent, and keeps it once the channel closes.
fn swarm_upload(kind: SwarmControllerKind) {
    let mut p = Pair::under(kind, options());
    for _ in 0..10 {
        p.write(1);
        for _ in 0..5 {
            p.tick(50);
        }
    }
    let data = p.seed.runner.peer_metrics(p.seed.peer, p.now).unwrap();
    let upload = p.seed.runner.swarm_upload(p.seed.swarm).unwrap();
    let sent: usize = p.frames.iter().map(Vec::len).sum();
    assert!(data.metrics.write.count >= 8 * MUNRO as u64);
    assert!(upload > data.metrics.write.count && upload <= sent as u64);
    assert_eq!(p.leech.runner.swarm_upload(p.leech.swarm), Some(0));
    p.seed.runner.stop_swarm(p.seed.peer, p.seed.swarm);
    assert_eq!(p.seed.runner.swarm_upload(p.seed.swarm), Some(upload));
}

#[test]
fn a_swarms_upload_outlives_its_channels() {
    swarm_upload(LEGACY);
}

/// The seed's and the leech's stream rates in a swarm of `streams` after 6 s
/// of a munro every 250 ms, 256 KiB a second, and the leech's once the last
/// second's frames to it came again; none before a chunk is written.
fn stream_rates(kind: SwarmControllerKind, streams: usize) -> [Option<u64>; 3] {
    let o = SwarmOptions {
        stream_count: streams,
        ..options()
    };
    let mut p = Pair::made(kind, o.clone(), o, |_| {});
    p.tick(50);
    assert_eq!(p.seed.runner.stream_rate(p.seed.swarm), None);
    let mut last = 0;
    for i in 0..24 {
        if i == 20 {
            last = p.to_leech.len();
        }
        p.write(1);
        for _ in 0..5 {
            p.tick(50);
        }
    }
    let [seed, leech] = [&p.seed, &p.leech].map(|n| n.runner.stream_rate(n.swarm));
    let at = Some(Stamp::from_nanos(p.now.unix_nanos()));
    for f in &p.to_leech[last..] {
        let read = FrameRead {
            started: at,
            read: at,
            len: 4 + f.len(),
        };
        p.leech
            .runner
            .handle_frame(p.leech.peer, p.now, read, f)
            .unwrap();
    }
    [seed, leech, p.leech.runner.stream_rate(p.leech.swarm)]
}

/// A controller that measures the stream rate reads the source's, on the
/// seed and the leech alike, over one stream or several, and a chunk that
/// comes again doesn't count again.
fn stream_rate(kind: SwarmControllerKind) {
    let want = 4.0 * MUNRO as f64;
    for streams in [1, 4] {
        let [seed, leech, again] = stream_rates(kind, streams);
        for rate in [seed, leech] {
            let rate = rate.unwrap() as f64;
            assert!(
                (rate / want - 1.0).abs() < 0.1,
                "{streams} streams: {rate}, want {want}"
            );
        }
        assert_eq!(again, leech, "{streams} streams");
    }
}

#[test]
fn the_stream_rate_is_the_sources() {
    stream_rate(LEGACY);
}

/// After a writer reset the stream restarts at bin 0 under a new epoch.
/// The leech must forget the seed's old newest HAVE, or it would ask for
/// nothing until the new stream passed the old position.
fn writer_reset(kind: SwarmControllerKind) {
    let mut p = Pair::under(kind, options());
    p.tick(100);
    p.write(8);
    for _ in 0..20 {
        p.tick(50);
    }
    assert!(!p.read().unwrap().is_empty());

    p.now += Duration::from_millis(10);
    p.seed
        .runner
        .reset_writer(p.seed.swarm, &mut p.writer, p.now)
        .unwrap();
    p.written = 0;
    for _ in 0..10 {
        p.write(1);
        for _ in 0..5 {
            p.tick(50);
        }
    }
    assert_eq!(p.read(), Err(store::Error::StreamReset));
    let swarm = p.leech.runner.swarm(p.leech.swarm).unwrap();
    p.leech.reader = swarm.reader();
    let start = p.leech.reader.offset(swarm.store()).unwrap();
    let got = p.read().unwrap();
    assert!(start < 2 * MUNRO as u64, "{start}");
    assert_eq!(start + got.len() as u64, p.written);
    assert!(
        got.iter()
            .enumerate()
            .all(|(i, &b)| b == byte(start + i as u64))
    );
}

#[test]
fn writer_reset_restarts_the_stream() {
    writer_reset(LEGACY);
}

/// A handshake whose swarm options don't match the leech's fails the frame.
fn incompatible_handshake(kind: SwarmControllerKind) {
    let mut p = Pair::under(
        kind,
        SwarmOptions {
            chunk_size: 512,
            ..options()
        },
    );
    p.now = t(100);
    p.seed.runner.handle_timeout(p.now);
    let e = p.pump().unwrap_err();
    assert_eq!(
        e,
        RunnerError::Handshake(HandshakeError::IncompatibleChunkSize)
    );
}

#[test]
fn incompatible_handshake_fails_the_frame() {
    incompatible_handshake(LEGACY);
}

/// A channel runs once per peer and swarm, on a channel id of its own, of
/// a peer and a swarm the runner has.
fn run_swarm_refusals(kind: SwarmControllerKind) {
    let mut p = Pair::under(kind, options());
    let r = &mut p.leech.runner;
    let (s, peer) = (p.leech.swarm, p.leech.peer);
    assert_eq!(
        r.run_swarm(peer, s, 9, 9, t(0)),
        Err(RunnerError::ChannelRunning)
    );
    let other = r.add_swarm(Swarm::new(SwarmId::new(&[1; 32]), options()).unwrap());
    assert_eq!(
        r.run_swarm(peer, other, 2, 9, t(0)),
        Err(RunnerError::ChannelInUse)
    );
    r.run_swarm(peer, other, 3, 9, t(0)).unwrap();
    let gone = r.add_peer(b"x", t(0));
    r.remove_peer(gone);
    assert_eq!(
        r.run_swarm(gone, s, 4, 4, t(0)),
        Err(RunnerError::UnknownPeer)
    );
    assert!(r.remove_swarm(other).is_some());
    assert_eq!(
        r.run_swarm(peer, other, 4, 4, t(0)),
        Err(RunnerError::UnknownSwarm)
    );
    assert_eq!(
        r.handle_frame(gone, t(0), FrameRead::default(), &[]),
        Err(RunnerError::UnknownPeer)
    );
}

#[test]
fn run_swarm_errors() {
    run_swarm_refusals(LEGACY);
}

#[test]
fn scheduler_lives_with_its_channels() {
    let mut p = Pair::new(options());
    p.tick(100);
    assert!(
        p.leech
            .runner
            .legacy()
            .unwrap()
            .swarm_stats(p.leech.swarm)
            .is_some()
    );
    p.leech.runner.stop_swarm(p.leech.peer, p.leech.swarm);
    assert!(
        p.leech
            .runner
            .legacy()
            .unwrap()
            .swarm_stats(p.leech.swarm)
            .is_none()
    );
    assert!(
        p.leech
            .runner
            .channel_stats(p.leech.peer, p.leech.swarm)
            .is_none()
    );
    // Frames for the stopped channel are skipped.
    p.pump().unwrap();
    p.leech.runner.remove_peer(p.leech.peer);
    assert_eq!(
        p.leech
            .runner
            .poll_transmit(p.leech.peer, p.now, &mut [0; 64]),
        0
    );
    assert!(
        p.leech
            .runner
            .legacy()
            .unwrap()
            .peer_stats(p.leech.peer)
            .is_none()
    );
}

/// Subscribes a hybrid leech to the seed's stream (the seed's allocation
/// pinned to it) and pushes it `munros`.
fn push_to_leech(p: &mut Pair, munros: usize) {
    p.seed
        .runner
        .legacy_mut()
        .unwrap()
        .pin_seed_allocation(p.seed.swarm, Some(vec![vec![p.seed.peer]]))
        .unwrap();
    p.tick(100);
    p.leech
        .runner
        .legacy_mut()
        .unwrap()
        .request_stream(p.leech.peer, p.leech.swarm, 0, Bin(0))
        .unwrap();
    for _ in 0..munros {
        p.write(1);
        for _ in 0..5 {
            p.tick(50);
        }
    }
}

/// A hybrid transfer with the leech's forecast log on.
fn forecast_transfer() -> Pair {
    let mut p = Pair::with(hybrid(), hybrid());
    p.leech.runner.legacy_mut().unwrap().set_forecasts(true);
    push_to_leech(&mut p, 4);
    p
}

#[test]
fn the_forecast_log_outlives_its_scheduler_and_swarm() {
    let take = |n: &mut Node| {
        (
            n.runner.legacy_mut().unwrap().take_forecasts(n.swarm),
            n.runner.legacy_mut().unwrap().take_held(n.swarm),
        )
    };
    let mut p = forecast_transfer();
    let want = take(&mut p.leech);
    assert!(!want.0.0.is_empty() && !want.1.is_empty());
    assert_eq!(take(&mut p.leech), Default::default());

    // The scheduler goes with the last channel.
    let mut p = forecast_transfer();
    p.leech.runner.stop_swarm(p.leech.peer, p.leech.swarm);
    assert!(
        p.leech
            .runner
            .legacy()
            .unwrap()
            .swarm_stats(p.leech.swarm)
            .is_none()
    );
    assert_eq!(take(&mut p.leech), want);
    assert_eq!(take(&mut p.leech), Default::default());

    // A new scheduler's log follows the old one's.
    let mut p = forecast_transfer();
    for (n, ids) in [(&mut p.seed, (1, 2)), (&mut p.leech, (2, 1))] {
        n.runner.stop_swarm(n.peer, n.swarm);
        n.runner
            .run_swarm(n.peer, n.swarm, ids.0, ids.1, p.now)
            .unwrap();
    }
    push_to_leech(&mut p, 2);
    let ((forecasts, _), held) = take(&mut p.leech);
    assert!(forecasts.len() > want.0.0.len() && forecasts.starts_with(&want.0.0));
    assert!(held.len() > want.1.len() && held.starts_with(&want.1));

    // The swarm goes.
    let mut p = forecast_transfer();
    assert!(p.leech.runner.remove_swarm(p.leech.swarm).is_some());
    assert_eq!(take(&mut p.leech), want);
    assert_eq!(p.leech.runner.legacy().unwrap().kept_removed_logs(), 0);
}

/// The seed's seed log, with the request log on, outlives its scheduler and
/// its swarm as the other decision logs do; the leech, no seed, keeps none.
#[test]
fn the_seed_log_outlives_its_scheduler_and_swarm() {
    use crate::{SeedClose, SeedDecisionKind, SendFate, SendHow};
    let run = || {
        let mut p = Pair::with(hybrid(), hybrid());
        p.seed.runner.legacy_mut().unwrap().set_request_log(true);
        p.leech.runner.legacy_mut().unwrap().set_request_log(true);
        push_to_leech(&mut p, 2);
        p
    };
    let take = |n: &mut Node| n.runner.legacy_mut().unwrap().take_seed_log(n.swarm);
    // The live scheduler's: the leech's request, granted by the pin, and
    // the pushes written to it.
    let mut p = run();
    let live = take(&mut p.seed);
    assert!(live.decisions.iter().any(|d| matches!(
        d.kind,
        SeedDecisionKind::Request(r) if r.granted && r.rule == crate::AdmitRule::Pin
    )));
    assert!(
        live.sends
            .iter()
            .any(|s| s.how == SendHow::Push && s.fate == SendFate::Written)
    );
    assert_eq!(live.lost, 0);
    assert_eq!(take(&mut p.seed), Default::default());
    assert_eq!(take(&mut p.leech), Default::default());
    // The subscription ends with the channel.
    let closed = |kept: &crate::SeedLogTake| {
        kept.decisions.starts_with(&live.decisions)
            && kept.sends.starts_with(&live.sends)
            && kept.decisions[live.decisions.len()..].iter().any(|d| {
                matches!(
                    d.kind,
                    SeedDecisionKind::Closed {
                        why: SeedClose::Channel,
                        ..
                    }
                )
            })
    };

    // The scheduler goes with the last channel: what it held stays.
    let mut p = run();
    p.seed.runner.stop_swarm(p.seed.peer, p.seed.swarm);
    assert!(
        p.seed
            .runner
            .legacy()
            .unwrap()
            .swarm_stats(p.seed.swarm)
            .is_none()
    );
    let kept = take(&mut p.seed);
    assert!(closed(&kept), "{kept:?}");
    assert_eq!(take(&mut p.seed), Default::default());

    // The swarm goes.
    let mut p = run();
    assert!(p.seed.runner.remove_swarm(p.seed.swarm).is_some());
    let kept = take(&mut p.seed);
    assert!(closed(&kept), "{kept:?}");
    assert_eq!(take(&mut p.seed), Default::default());
    // Kept with the request log's, it goes once they're taken too.
    let (r, s) = (&mut p.seed.runner, p.seed.swarm);
    r.legacy_mut().unwrap().take_held(s);
    r.legacy_mut().unwrap().take_held_lost(s);
    r.legacy_mut().unwrap().take_haves(s);
    r.legacy_mut().unwrap().take_requests(s);
    assert_eq!(r.legacy().unwrap().kept_removed_logs(), 0);
}

#[test]
fn the_held_log_has_every_chunk_a_seed_writes_with_or_without_a_channel() {
    let mut p = Pair::with(hybrid(), hybrid());
    p.seed.runner.legacy_mut().unwrap().set_forecasts(true);
    push_to_leech(&mut p, 2);
    let pushed = p.seed.runner.legacy_mut().unwrap().take_held(p.seed.swarm);
    let chunks = pushed.len();
    assert!(chunks > 0 && chunks.is_multiple_of(2), "{pushed:?}");
    // The scheduler goes with the last channel; the runner logs the
    // seed's writes in its place, each at its write.
    p.seed.runner.stop_swarm(p.seed.peer, p.seed.swarm);
    assert!(
        p.seed
            .runner
            .legacy()
            .unwrap()
            .swarm_stats(p.seed.swarm)
            .is_none()
    );
    p.tick(50);
    p.write(2);
    let alone = p.seed.runner.legacy_mut().unwrap().take_held(p.seed.swarm);
    let next: Vec<Bin> = (0..chunks as u64)
        .map(|i| Bin(2 * (chunks as u64 + i)))
        .collect();
    assert_eq!(alone.iter().map(|h| h.bin).collect::<Vec<_>>(), next);
    assert!(alone.iter().all(|h| h.at == p.now), "{alone:?}");
    assert!(
        p.seed
            .runner
            .legacy_mut()
            .unwrap()
            .take_held(p.seed.swarm)
            .is_empty()
    );
}

#[test]
fn the_parent_log_outlives_its_scheduler_and_swarm() {
    let mut p = Pair::with(hybrid(), hybrid());
    p.leech.runner.legacy_mut().unwrap().set_parent_log(true);
    push_to_leech(&mut p, 2);
    let (peer, swarm) = (p.leech.peer, p.leech.swarm);
    let open = crate::ParentChange {
        swarm,
        stream: 0,
        parent: Some(peer),
        why: crate::ParentWhy::Open,
    };
    let lost = crate::ParentChange {
        parent: None,
        why: crate::ParentWhy::Lost,
        ..open
    };
    assert_eq!(
        p.leech.runner.legacy_mut().unwrap().take_parent_changes(),
        (vec![open], 0)
    );
    assert_eq!(
        p.leech.runner.legacy_mut().unwrap().take_parent_changes(),
        Default::default()
    );

    // The scheduler goes with the last channel, and the swarm with it.
    p.leech.runner.stop_swarm(peer, swarm);
    assert!(
        p.leech
            .runner
            .legacy()
            .unwrap()
            .swarm_stats(swarm)
            .is_none()
    );
    assert!(p.leech.runner.remove_swarm(swarm).is_some());
    assert_eq!(
        p.leech.runner.legacy_mut().unwrap().take_parent_changes(),
        (vec![lost], 0)
    );

    // Off, it keeps nothing.
    let mut p = Pair::with(hybrid(), hybrid());
    push_to_leech(&mut p, 2);
    assert_eq!(
        p.leech.runner.legacy_mut().unwrap().take_parent_changes(),
        Default::default()
    );
}

/// A frame's payload on a channel the runner doesn't run is skipped, and a
/// truncated channel header fails the frame.
fn unknown_channels(kind: SwarmControllerKind) {
    let mut p = Pair::under(kind, options());
    let mut frame = vec![0u8; 64];
    let mut cw = ChannelWriter::new(&mut frame, 77);
    cw.write(&Message::Have(Have { bin: Bin(4) })).unwrap();
    let n = cw.finish();
    p.leech
        .runner
        .handle_frame(p.leech.peer, t(0), FrameRead::default(), &frame[..n])
        .unwrap();
    // A truncated channel header fails the frame.
    assert!(
        p.leech
            .runner
            .handle_frame(p.leech.peer, t(0), FrameRead::default(), &frame[..n - 1])
            .is_err()
    );
}

#[test]
fn unknown_channels_are_skipped() {
    unknown_channels(LEGACY);
}

/// A PUSH_READ is counted and dropped, whatever it claims, at a parent and
/// at a child: the rest of its payload is handled, and nothing else moves.
#[test]
fn push_reads_are_dropped() {
    let unit = PushReadUnit {
        bin: Bin(7),
        bytes: 33_800,
        span: 23_600,
    };
    let most = PushReadUnit {
        bin: Bin(u64::MAX),
        bytes: u64::MAX,
        span: u64::MAX,
    };
    let read = |older, newest| Message::PushRead(PushRead { older, newest });
    let reads = [read(None, unit), read(Some(unit), most)];
    let run = |reads: &[Message<'_>]| {
        let mut p = Pair::with(hybrid(), hybrid());
        push_to_leech(&mut p, 2);
        let ends: Vec<_> = [(1, &mut p.seed), (2, &mut p.leech)]
            .into_iter()
            .map(|(channel, n)| {
                let mut frame = vec![0u8; 256];
                let mut cw = ChannelWriter::new(&mut frame, channel);
                for m in reads.iter().chain([&Message::Ping(Ping { nonce: 9 })]) {
                    cw.write(m).unwrap();
                }
                let len = cw.finish();
                n.runner
                    .handle_frame(n.peer, p.now, FrameRead::default(), &frame[..len])
                    .unwrap();
                let stats = n.runner.channel_stats(n.peer, n.swarm).unwrap();
                let events: Vec<_> = core::iter::from_fn(|| n.runner.poll_event()).collect();
                (stats, events)
            })
            .collect();
        for _ in 0..10 {
            p.tick(50);
        }
        push_to_leech(&mut p, 2);
        (ends, p.frames)
    };
    let (with, frames) = run(&reads);
    let (without, plain) = run(&[]);
    assert!(frames.len() > 10);
    assert_eq!(frames, plain);
    let len: usize = reads.iter().map(Message::encoded_len).sum();
    for ((stats, events), (plain, plain_events)) in with.into_iter().zip(without) {
        let inbound = ChannelMetrics {
            push_read: 2,
            push_read_bytes: len as u64,
            ..plain.inbound
        };
        assert_eq!(stats, ChannelStats { inbound, ..plain });
        assert_eq!(events, plain_events);
        assert_eq!((stats.inbound.rejected, plain.inbound.push_read), (0, 0));
    }
}

/// A new channel's handshake goes by the next tick, a frame read draws an
/// answer, and a write through the swarm's guard draws HAVEs, each told by
/// an event.
fn events(kind: SwarmControllerKind) {
    let mut p = Pair::under(kind, options());
    // The legacy controller queues the new channel's handshake for the
    // next tick.
    if kind == LEGACY {
        assert!(!p.seed.runner.wants_transmit(p.seed.peer));
        assert_eq!(p.seed.runner.poll_timeout(), Some(t(0) + TICK_INTERVAL));
    }
    p.seed.runner.handle_timeout(t(0) + TICK_INTERVAL);
    let events: Vec<_> = core::iter::from_fn(|| p.seed.runner.poll_event()).collect();
    assert!(events.contains(&Event::Transmit(p.seed.peer)), "{events:?}");
    assert!(p.seed.runner.wants_transmit(p.seed.peer));
    let mut buf = vec![0u8; MTU];
    let n = p.seed.runner.poll_transmit(p.seed.peer, t(100), &mut buf);
    assert!(n > 0);
    assert!(!p.seed.runner.wants_transmit(p.seed.peer));

    // The leech answers a frame right away.
    p.leech
        .runner
        .handle_frame(p.leech.peer, t(100), FrameRead::default(), &buf[..n])
        .unwrap();
    let events: Vec<_> = core::iter::from_fn(|| p.leech.runner.poll_event()).collect();
    assert!(
        events.contains(&Event::Transmit(p.leech.peer)),
        "{events:?}"
    );

    // Publishing through the guard reaches the scheduler: HAVEs go out.
    p.now = t(100);
    p.pump().unwrap();
    {
        let mut s = p.seed.runner.swarm_mut(p.seed.swarm, t(150)).unwrap();
        p.writer.write(&mut s, t(150), &vec![1u8; MUNRO]).unwrap();
    }
    p.seed.runner.handle_timeout(t(200));
    assert!(p.seed.runner.wants_transmit(p.seed.peer));
    let n = p.seed.runner.poll_transmit(p.seed.peer, t(200), &mut buf);
    let cfg = p.leech.runner.swarm(p.leech.swarm).unwrap().reader_config();
    let haves: usize = codec::FrameReader::new(&buf[..n])
        .map(|c| {
            let (_, payload) = c.unwrap();
            Reader::new(cfg, payload)
                .map(|m| m.unwrap())
                .filter(|m| matches!(m, Message::Have(_)))
                .count()
        })
        .sum();
    assert!(haves > 0);
}

#[test]
fn events_tell_the_driver_what_to_do() {
    events(LEGACY);
}

#[test]
fn weights_follow_useful_data() {
    // A seed with two leeches: only the seed's data is useful to the
    // leeches, so a leech weighs the seed at the maximum.
    let mut p = Pair::new(options());
    p.tick(100);
    for _ in 0..30 {
        p.write(1);
        p.tick(50);
        p.tick(50);
    }
    let w = p.leech.runner.peer_qos_weight(p.leech.peer);
    assert_eq!(w, Some(MAX_PEER_QOS_WEIGHT));
    let mut saw = false;
    while let Some(e) = p.leech.runner.poll_event() {
        saw |= matches!(
            e,
            Event::QosWeight {
                weight: MAX_PEER_QOS_WEIGHT,
                ..
            }
        );
    }
    assert!(saw);
    // The seed gets no useful data: its only peer keeps the maximum (an
    // equal share), set when the peer was added.
    assert_eq!(
        p.seed.runner.peer_qos_weight(p.seed.peer),
        Some(MAX_PEER_QOS_WEIGHT)
    );
}

/// Gives each peer `rates[i]` bytes of useful data per second for 3 s and
/// runs the weight update.
fn weights_for(rates: &[u64]) -> (Runner, Vec<PeerKey>) {
    let mut r = Runner::new(det_rng(9));
    let peers: Vec<PeerKey> = (0..rates.len())
        .map(|i| r.add_peer(&[i as u8], t(0)))
        .collect();
    while r.poll_event().is_some() {}
    for ms in (0..3000).step_by(100) {
        for (i, &rate) in rates.iter().enumerate() {
            r.core.peers[peers[i]].useful.add(rate / 10, t(ms));
        }
        r.handle_timeout(t(ms));
    }
    (r, peers)
}

#[test]
fn weights_normalize_to_the_top_peer() {
    // Weights are relative to the top contributor, so 30 equal
    // contributors all get the maximum; a share of the total would put
    // each under the floor and erase reciprocity.
    let (r, peers) = weights_for(&[100_000; 30]);
    for &p in &peers {
        assert_eq!(r.peer_qos_weight(p), Some(MAX_PEER_QOS_WEIGHT));
    }

    // Shares follow the rates, relative to the top one, down to the floor.
    let mut rates = vec![200_000, 100_000, 50_000, 1_000, 0];
    rates.extend([150_000; 25]);
    let (r, peers) = weights_for(&rates);
    let w: Vec<u64> = peers
        .iter()
        .map(|&p| r.peer_qos_weight(p).unwrap())
        .collect();
    assert_eq!(
        w[..5],
        [1000, 500, 250, MIN_PEER_QOS_WEIGHT, MIN_PEER_QOS_WEIGHT]
    );
    assert!(w[5..].iter().all(|&x| x == 750), "{w:?}");
}

#[test]
fn new_peers_get_an_initial_weight() {
    // vnic writers start at weight 1 until told otherwise: the runner
    // tells them at once.
    let mut r = Runner::new(det_rng(9));
    let a = r.add_peer(b"a", t(0));
    assert_eq!(r.peer_qos_weight(a), Some(MAX_PEER_QOS_WEIGHT));
    assert_eq!(
        r.poll_event(),
        Some(Event::QosWeight {
            peer: a,
            weight: MAX_PEER_QOS_WEIGHT
        })
    );

    // A newcomer gets the median of the current weights.
    let (mut r, _) = weights_for(&[200_000, 100_000, 10_000]);
    while r.poll_event().is_some() {}
    let n = r.add_peer(b"new", t(3000));
    assert_eq!(r.peer_qos_weight(n), Some(500));
    assert_eq!(
        r.poll_event(),
        Some(Event::QosWeight {
            peer: n,
            weight: 500
        })
    );

    // Without any useful data the update still runs: everyone gets the
    // maximum.
    let (r, peers) = weights_for(&[0, 0, 0]);
    for &p in &peers {
        assert_eq!(r.peer_qos_weight(p), Some(MAX_PEER_QOS_WEIGHT));
    }
    // Contributions that stop fall back to equal shares once they leave
    // the 60 s window.
    let (mut r, peers) = weights_for(&[100_000, 10_000]);
    assert_eq!(r.peer_qos_weight(peers[1]), Some(100));
    r.handle_timeout(t(3000) + Duration::from_secs(61));
    r.handle_timeout(t(3000) + Duration::from_secs(62));
    assert_eq!(r.peer_qos_weight(peers[1]), Some(MAX_PEER_QOS_WEIGHT));
}

#[test]
fn request_stream_waits_for_the_handshake() {
    // A STREAM_OPEN before the seed's handshake would be ignored, so the
    // request waits for the handshake.
    let mut p = Pair::new(options());
    let (peer, swarm) = (p.leech.peer, p.leech.swarm);
    assert_eq!(
        p.leech
            .runner
            .legacy_mut()
            .unwrap()
            .request_stream(peer, swarm, 0, Bin(0)),
        Err(RunnerError::HandshakePending)
    );
    p.tick(100);
    assert_eq!(
        p.leech
            .runner
            .legacy_mut()
            .unwrap()
            .request_stream(peer, swarm, 0, Bin(0)),
        Ok(())
    );
}

#[test]
fn stream_subscription_pushes_data() {
    // STREAM_REQUEST -> STREAM_OPEN -> pushes, through
    // `LegacyMut::request_stream`.
    let mut p = Pair::new(options());
    p.tick(100);
    p.write(2);
    for _ in 0..10 {
        p.tick(50);
    }
    p.leech
        .runner
        .legacy_mut()
        .unwrap()
        .request_stream(p.leech.peer, p.leech.swarm, 0, Bin(0))
        .unwrap();
    p.tick(100);
    assert_eq!(
        p.seed
            .runner
            .legacy()
            .unwrap()
            .swarm_stats(p.seed.swarm)
            .unwrap()
            .subscribers,
        1
    );
    assert_eq!(
        p.leech
            .runner
            .legacy()
            .unwrap()
            .swarm_stats(p.leech.swarm)
            .unwrap()
            .stream_sources,
        1
    );
    let requests_before = p
        .leech
        .runner
        .channel_stats(p.leech.peer, p.leech.swarm)
        .unwrap()
        .outbound
        .request;
    for _ in 0..10 {
        p.write(1);
        for _ in 0..5 {
            p.tick(50);
        }
    }
    let cs = p
        .leech
        .runner
        .channel_stats(p.leech.peer, p.leech.swarm)
        .unwrap();
    // The source's HAVEs mark its stream's bins requested, so the new
    // chunks arrive pushed, not pulled.
    assert_eq!(cs.outbound.request, requests_before, "{cs:?}");
    let swarm = p.leech.runner.swarm(p.leech.swarm).unwrap();
    let start = p.leech.reader.offset(swarm.store()).unwrap();
    let got = p.read().unwrap();
    assert_eq!(start + got.len() as u64, p.written);
    assert!(
        got.iter()
            .enumerate()
            .all(|(i, &b)| b == byte(start + i as u64))
    );

    // Cancelling the subscription returns to pull.
    p.leech
        .runner
        .legacy_mut()
        .unwrap()
        .cancel_stream(p.leech.peer, p.leech.swarm, 0)
        .unwrap();
    p.tick(100);
    assert_eq!(
        p.seed
            .runner
            .legacy()
            .unwrap()
            .swarm_stats(p.seed.swarm)
            .unwrap()
            .subscribers,
        0
    );
    assert_eq!(
        p.leech
            .runner
            .legacy()
            .unwrap()
            .swarm_stats(p.leech.swarm)
            .unwrap()
            .stream_sources,
        0
    );
    p.write(2);
    for _ in 0..10 {
        p.tick(50);
    }
    let got2 = p.read().unwrap();
    assert_eq!(got2.len(), 2 * MUNRO);
    assert!(
        p.leech
            .runner
            .channel_stats(p.leech.peer, p.leech.swarm)
            .unwrap()
            .outbound
            .request
            > requests_before
    );
}

#[test]
fn chunks_that_never_fit_are_dropped() {
    // A frame too small for a chunk and its integrity: the chunk is
    // dropped from the queue, so the peer doesn't spin writing empty
    // frames.
    let mut p = Pair::new(options());
    p.tick(100);
    p.tick(100);
    p.write(1);
    let mut buf = vec![0u8; MTU];
    for _ in 0..10 {
        p.now += Duration::from_millis(100);
        p.seed.runner.handle_timeout(p.now);
        p.leech.runner.handle_timeout(p.now);
        while p.seed.runner.wants_transmit(p.seed.peer) {
            let n = p.seed.runner.poll_transmit(p.seed.peer, p.now, &mut buf);
            if n == 0 {
                break;
            }
            p.leech
                .runner
                .handle_frame(p.leech.peer, p.now, FrameRead::default(), &buf[..n])
                .unwrap();
        }
        while p.leech.runner.wants_transmit(p.leech.peer) {
            let n = p.leech.runner.poll_transmit(p.leech.peer, p.now, &mut buf);
            if n == 0 {
                break;
            }
            p.seed
                .runner
                .handle_frame(p.seed.peer, p.now, FrameRead::default(), &buf[..n])
                .unwrap();
        }
        if p.seed
            .runner
            .legacy()
            .unwrap()
            .peer_stats(p.seed.peer)
            .unwrap()
            .queued_data[1]
            > 0
        {
            break;
        }
    }
    assert!(
        p.seed
            .runner
            .legacy()
            .unwrap()
            .peer_stats(p.seed.peer)
            .unwrap()
            .queued_data[1]
            > 0
    );
    let mut small = [0u8; 300];
    let mut polls = 0;
    while p.seed.runner.wants_transmit(p.seed.peer) {
        p.seed.runner.poll_transmit(p.seed.peer, p.now, &mut small);
        polls += 1;
        assert!(polls < 1000, "spinning");
    }
    assert_eq!(
        p.seed
            .runner
            .legacy()
            .unwrap()
            .peer_stats(p.seed.peer)
            .unwrap()
            .queued_data,
        [0, 0]
    );
}

impl Pair {
    /// Hands the seed frames from the leech requesting the chunks
    /// `chunks`, as a peer that never cancels and never reads would.
    fn request(&mut self, chunks: impl IntoIterator<Item = u64>) {
        self.request_bins(chunks.into_iter().map(|x| Bin(2 * x)));
    }

    /// Hands the seed frames from the leech requesting `bins`.
    fn request_bins(&mut self, bins: impl IntoIterator<Item = Bin>) {
        let bins: Vec<Bin> = bins.into_iter().collect();
        for part in bins.chunks(128) {
            let mut frame = vec![0u8; MTU];
            let mut cw = ChannelWriter::new(&mut frame, 1);
            for &bin in part {
                cw.write(&Message::Request(crate::codec::Request {
                    bin,
                    timestamp: self.now,
                }))
                .unwrap();
            }
            let n = cw.finish();
            self.seed
                .runner
                .handle_frame(self.seed.peer, self.now, FrameRead::default(), &frame[..n])
                .unwrap();
        }
    }

    fn seed_window_start(&self) -> u64 {
        let swarm = self.seed.runner.swarm(self.seed.swarm).unwrap();
        swarm.store().window_start().base_offset()
    }

    /// Hands the seed a frame from the leech holding `messages`.
    fn send_seed(&mut self, messages: &[Message<'_>]) {
        let mut frame = vec![0u8; MTU];
        let mut cw = ChannelWriter::new(&mut frame, 1);
        for m in messages {
            cw.write(m).unwrap();
        }
        let n = cw.finish();
        self.seed
            .runner
            .handle_frame(self.seed.peer, self.now, FrameRead::default(), &frame[..n])
            .unwrap();
    }
}

/// A pair of `o` swarms whose seed pushes to the leech (in hybrid mode its
/// allocation is pinned to it), with two munros written, and the leech's
/// STREAM_REQUEST of the stream from its first chunk and its STREAM_CANCEL.
fn resubscribing(o: SwarmOptions) -> (Pair, Message<'static>, Message<'static>) {
    let mut p = Pair::with(o.clone(), o);
    p.seed
        .runner
        .legacy_mut()
        .unwrap()
        .pin_seed_allocation(p.seed.swarm, Some(vec![vec![p.seed.peer]]))
        .unwrap();
    p.tick(100);
    p.tick(100);
    p.write(2);
    let request = Message::StreamRequest(crate::codec::StreamRequest {
        stream: 0,
        bin: Bin(0),
    });
    let cancel = Message::StreamCancel(crate::codec::StreamCancel { stream: 0 });
    (p, request, cancel)
}

/// The pushes queued to the leech.
fn pushes(p: &Pair) -> usize {
    p.seed
        .runner
        .legacy()
        .unwrap()
        .peer_stats(p.seed.peer)
        .unwrap()
        .queued_data[0]
}

/// The chunks the seed has stored, all of the one stream.
fn stored(p: &Pair) -> usize {
    let options = p.seed.runner.swarm(p.seed.swarm).unwrap().options();
    assert_eq!(options.stream_count, 1);
    usize::try_from(p.written).unwrap() / options.chunk_size
}

/// What the seed's tap shows of its pushes to the leech.
#[derive(Debug, PartialEq)]
struct Drained {
    /// The chunks written, and the times their pushes were queued at.
    sent: usize,
    queued: std::collections::BTreeSet<Time>,
    /// The pushes dropped stale, counted by the time they were queued at,
    /// and those dropped otherwise.
    stale: BTreeMap<Time, usize>,
    dropped: usize,
}

/// Drains the seed's pushes to the leech, which reads nothing, and tells
/// what became of them.
fn drain_pushes(p: &mut Pair) -> Drained {
    drain_pushes_in_order(p).0
}

/// [`drain_pushes`], and the chunks written, in order, each with the time
/// its push was queued at.
fn drain_pushes_in_order(p: &mut Pair) -> (Drained, Vec<(u64, Time)>) {
    let mut buf = vec![0u8; MTU];
    for _ in 0..1000 {
        if pushes(p) == 0 {
            break;
        }
        p.now += Duration::from_millis(1);
        p.seed.runner.handle_timeout(p.now);
        while p.seed.runner.wants_transmit(p.seed.peer)
            && p.seed.runner.poll_transmit(p.seed.peer, p.now, &mut buf) > 0
        {}
    }
    assert_eq!(pushes(p), 0);
    let mut d = Drained {
        sent: 0,
        queued: Default::default(),
        stale: BTreeMap::new(),
        dropped: 0,
    };
    let mut written = Vec::new();
    p.seed.runner.drain_tap(|e| match e.kind {
        TapKind::DataSent {
            push: true,
            bin,
            queued,
        } => {
            d.sent += usize::try_from(bin.base_length()).unwrap();
            d.queued.insert(queued);
            for x in (bin.base_left().0..=bin.base_right().0).step_by(2) {
                written.push((x / 2, queued));
            }
        }
        TapKind::PushStale { queued, .. } => *d.stale.entry(queued).or_default() += 1,
        TapKind::DataDropped { push: true, .. } => d.dropped += 1,
        _ => {}
    });
    (d, written)
}

/// `chunks` written once, their pushes queued at `at`, the `stale` pushes
/// (how many were queued at a time) dropped stale and none dropped
/// otherwise.
fn written_once(chunks: usize, at: Time, stale: &[(Time, usize)]) -> Drained {
    Drained {
        sent: chunks,
        queued: [at].into(),
        stale: stale.iter().copied().collect(),
        dropped: 0,
    }
}

#[test]
fn a_resubscription_queues_each_push_once() {
    // A leech that requests a stream and cancels it, over and over, before
    // anything is sent: the backlog's chunks are queued once, not once per
    // request, and those stored while it was unsubscribed join them once.
    let (mut p, request, cancel) = resubscribing(hybrid());
    p.seed.runner.set_tap(TapLevel::All);
    p.send_seed(&[request]);
    let once = pushes(&p);
    assert_eq!(once, stored(&p));
    for _ in 0..8 {
        p.send_seed(&[cancel]);
        p.send_seed(&[request]);
        assert_eq!(pushes(&p), once);
    }
    p.send_seed(&[cancel]);
    p.write(1);
    assert_eq!(pushes(&p), once);
    p.send_seed(&[request]);
    let new = stored(&p) - once;
    assert!(new > 0);
    assert_eq!(pushes(&p), once + new);
    p.send_seed(&[cancel]);
    p.send_seed(&[request]);
    assert_eq!(pushes(&p), once + new);
    assert_eq!(
        p.seed
            .runner
            .legacy()
            .unwrap()
            .peer_stats(p.seed.peer)
            .unwrap()
            .dropped,
        0
    );
    let at = p.now;
    assert_eq!(drain_pushes(&mut p), written_once(once + new, at, &[]));
}

#[test]
fn a_pull_resubscription_queues_each_push_once() {
    // Outside hybrid mode pushes carry no time and never go stale: a leech
    // that cancels and requests again, however long after, finds the
    // backlog's pushes queued as they were, none dropped stale and none
    // queued twice.
    let (mut p, request, cancel) = resubscribing(pull());
    p.seed.runner.set_tap(TapLevel::All);
    p.send_seed(&[request]);
    let once = pushes(&p);
    assert_eq!(once, stored(&p));
    for _ in 0..4 {
        p.now += crate::swarm_controller::legacy::scheduler_peer::push::PUSH_STALE * 2;
        p.send_seed(&[cancel]);
        p.send_seed(&[request]);
        assert_eq!(pushes(&p), once);
    }
    assert_eq!(drain_pushes(&mut p), written_once(once, Time::EPOCH, &[]));
}

#[test]
fn a_resubscription_keeps_fresh_pushes_as_they_are() {
    // The leech cancels and requests again while the backlog's pushes are
    // fresh: they keep their place and the first request's time (a request
    // doesn't extend a push's wait), and none is queued twice.
    let (mut p, request, cancel) = resubscribing(hybrid());
    p.seed.runner.set_tap(TapLevel::All);
    p.send_seed(&[request]);
    let first = p.now;
    let once = pushes(&p);
    assert_eq!(once, stored(&p));
    p.now += crate::swarm_controller::legacy::scheduler_peer::push::PUSH_STALE / 2;
    p.send_seed(&[cancel]);
    p.send_seed(&[request]);
    assert_eq!(pushes(&p), once);
    assert_eq!(drain_pushes(&mut p), written_once(once, first, &[]));
}

#[test]
fn a_request_from_an_earlier_bin_writes_the_kept_pushes_first() {
    // The leech subscribes from the backlog's middle, then, while those
    // pushes are fresh, from its first chunk: the pushes queued for the
    // first request keep their place and time, ahead of those of the
    // chunks before the middle, which join the queue's back with the
    // second request's time.
    let (mut p, from_first, _) = resubscribing(hybrid());
    p.seed.runner.set_tap(TapLevel::All);
    let n = u64::try_from(stored(&p)).unwrap();
    let mid = n / 2;
    p.send_seed(&[Message::StreamRequest(crate::codec::StreamRequest {
        stream: 0,
        bin: Bin(2 * mid),
    })]);
    let first = p.now;
    assert_eq!(pushes(&p), usize::try_from(n - mid).unwrap());
    p.now += crate::swarm_controller::legacy::scheduler_peer::push::PUSH_STALE / 2;
    let second = p.now;
    p.send_seed(&[from_first]);
    assert_eq!(pushes(&p), usize::try_from(n).unwrap());
    let (_, written) = drain_pushes_in_order(&mut p);
    let kept = (mid..n).map(|x| (x, first));
    let new = (0..mid).map(|x| (x, second));
    assert_eq!(written, kept.chain(new).collect::<Vec<_>>());
}

#[test]
fn a_resubscription_after_a_stall_pushes_the_backlog() {
    // The link stalls with the backlog queued, past PUSH_STALE, and the
    // leech cancels and requests again: the stale pushes are dropped, with
    // the first request's time, and each chunk is queued once more, with
    // the new request's, so the drained link writes every one.
    let (mut p, request, cancel) = resubscribing(hybrid());
    p.send_seed(&[request]);
    let first = p.now;
    let once = pushes(&p);
    assert_eq!(once, stored(&p));
    p.seed.runner.set_tap(TapLevel::All);
    p.now += crate::swarm_controller::legacy::scheduler_peer::push::PUSH_STALE
        + Duration::from_millis(500);
    let again = p.now;
    p.send_seed(&[cancel]);
    p.send_seed(&[request]);
    assert_eq!(pushes(&p), once);
    assert_eq!(
        drain_pushes(&mut p),
        written_once(once, again, &[(first, once)])
    );
    let st = p
        .seed
        .runner
        .legacy()
        .unwrap()
        .push_stats(p.seed.swarm)
        .unwrap();
    assert_eq!(st.stale_drops, once as u64);
    assert_eq!(
        p.seed
            .runner
            .legacy()
            .unwrap()
            .peer_stats(p.seed.peer)
            .unwrap()
            .dropped,
        0
    );
}

#[test]
fn a_resubscription_at_push_stale_keeps_the_pushes() {
    // The leech cancels and requests again exactly PUSH_STALE after its
    // first request: the pushes have waited PUSH_STALE, not past it, so
    // they stay queued with their time, and the next write, past it, drops
    // them stale.
    let (mut p, request, cancel) = resubscribing(hybrid());
    p.seed.runner.set_tap(TapLevel::All);
    p.send_seed(&[request]);
    let first = p.now;
    let once = pushes(&p);
    assert_eq!(once, stored(&p));
    p.now += crate::swarm_controller::legacy::scheduler_peer::push::PUSH_STALE;
    p.send_seed(&[cancel]);
    p.send_seed(&[request]);
    assert_eq!(pushes(&p), once);
    let none_written = Drained {
        sent: 0,
        queued: Default::default(),
        stale: [(first, once)].into(),
        dropped: 0,
    };
    assert_eq!(drain_pushes(&mut p), none_written);
}

#[test]
fn a_request_flood_queues_at_most_a_window_of_answers() {
    let mut p = Pair::with(hybrid(), hybrid());
    p.tick(100);
    p.tick(100);
    let window = hybrid().live_window as u64;
    // Two windows written: the first has left the seed's store.
    while p.seed_window_start() < window {
        p.write(1);
    }
    let from = p.seed_window_start();
    let queued = |p: &Pair| {
        p.seed
            .runner
            .legacy()
            .unwrap()
            .peer_stats(p.seed.peer)
            .unwrap()
            .queued_data[1]
    };
    let dropped = |p: &Pair| {
        p.seed
            .runner
            .legacy()
            .unwrap()
            .swarm_counters(p.seed.swarm)
            .unwrap()
            .answers_dropped
    };

    // Every chunk of the window, three times, then bins of two of them and
    // one of half a window: each chunk is queued once.
    assert_eq!(from % 2, 0);
    for _ in 0..3 {
        p.request(from..from + window);
    }
    p.request_bins((from..from + window).step_by(2).map(|x| Bin::new(1, x / 2)));
    p.request_bins([Bin::new(9, from.div_ceil(512))]);
    assert_eq!(queued(&p), window as usize);

    // Chunks before the window can't be sent, nor those past its span:
    // none is queued.
    p.request(0..from);
    p.request(from + window..from + 2 * window);
    assert_eq!(queued(&p), window as usize);
    assert_eq!(dropped(&p), from + window);
    assert_eq!(
        p.seed
            .runner
            .legacy()
            .unwrap()
            .peer_stats(p.seed.peer)
            .unwrap()
            .dropped,
        0
    );

    // Once the window moves past them, the queued answers go with the
    // peer's next request.
    while p.seed_window_start() < from + window {
        p.write(1);
    }
    let next = p.seed_window_start();
    p.request([next]);
    assert_eq!(queued(&p), 1);
    assert_eq!(dropped(&p), from + 2 * window);
}

#[test]
fn idle_peers_dont_tick() {
    // Peers without running channels have nothing to tick: no timer.
    let mut r = Runner::new(det_rng(3));
    let a = r.add_peer(b"a", t(0));
    let b = r.add_peer(b"b", t(0));
    assert_eq!(r.poll_timeout(), None);
    assert_eq!(r.peer_swarms(a).count(), 0);

    // A channel starts the clock, a full interval after it starts, even
    // after a long idle spell.
    let key = strims_crypto::key_from_seed(&[4; 32]);
    let s1 = r.add_swarm(Swarm::new(SwarmId::new(&key.public), options()).unwrap());
    let key2 = strims_crypto::key_from_seed(&[6; 32]);
    let s2 = r.add_swarm(Swarm::new(SwarmId::new(&key2.public), options()).unwrap());
    r.run_swarm(a, s1, 7, 1, t(60_000)).unwrap();
    assert_eq!(r.poll_timeout(), Some(t(60_000) + TICK_INTERVAL));
    r.run_swarm(a, s2, 3, 2, t(60_000)).unwrap();
    r.run_swarm(b, s2, 3, 2, t(60_000)).unwrap();
    // In our channel id order.
    assert_eq!(r.peer_swarms(a).collect::<Vec<_>>(), vec![s2, s1]);
    assert_eq!(r.peer_swarms(b).collect::<Vec<_>>(), vec![s2]);

    // When the last channel stops, the timer goes away again.
    r.stop_swarm(a, s1);
    assert_eq!(r.peer_swarms(a).collect::<Vec<_>>(), vec![s2]);
    r.stop_swarm(a, s2);
    r.remove_peer(b);
    assert_eq!(r.poll_timeout(), None);
    assert_eq!(r.peer_swarms(b).count(), 0);
}

#[test]
fn late_data_behind_the_window_is_ignored_as_stale() {
    // A frame of data held back until the leech's window has moved past
    // its chunks: they can't be stored or verified any more. The frame was
    // sent after the leech announced part of the munro, so it carries no
    // munro signature. It is a late answer, and it still answers the
    // request.
    let mut p = Pair::new(SwarmOptions {
        delivery_mode: crate::DeliveryMode::MANDATORY,
        ..options()
    });
    p.tick(100);
    p.tick(100);
    p.write(1);
    let mut held = None;
    let mut buf = vec![0u8; MTU];
    for _ in 0..40 {
        p.now += Duration::from_millis(100);
        p.seed.runner.handle_timeout(p.now);
        p.leech.runner.handle_timeout(p.now);
        while p.leech.runner.wants_transmit(p.leech.peer) {
            let n = p.leech.runner.poll_transmit(p.leech.peer, p.now, &mut buf);
            if n == 0 {
                break;
            }
            p.seed
                .runner
                .handle_frame(p.seed.peer, p.now, FrameRead::default(), &buf[..n])
                .unwrap();
        }
        // One frame per tick: a munro takes several, and the leech's HAVEs
        // reach the seed in between.
        if p.seed.runner.wants_transmit(p.seed.peer) {
            let n = p.seed.runner.poll_transmit(p.seed.peer, p.now, &mut buf);
            if n == 0 {
                continue;
            }
            let has_data =
                crate::codec::FrameReader::new(&buf[..n])
                    .flatten()
                    .any(|(_, payload)| {
                        crate::codec::Reader::new(
                            p.leech.runner.swarm(p.leech.swarm).unwrap().reader_config(),
                            payload,
                        )
                        .flatten()
                        .any(|m| matches!(m, crate::codec::Message::Data(_)))
                    });
            let announced = p
                .seed
                .runner
                .channel_stats(p.seed.peer, p.seed.swarm)
                .unwrap()
                .inbound
                .have
                > 0;
            if has_data && announced && held.is_none() {
                held = Some(buf[..n].to_vec());
            } else {
                p.leech
                    .runner
                    .handle_frame(p.leech.peer, p.now, FrameRead::default(), &buf[..n])
                    .unwrap();
            }
        }
        if held.is_some() {
            break;
        }
    }
    let held = held.unwrap();
    // More than a window of stream (1024 chunks) moves the leech past it.
    for _ in 0..24 {
        p.write(1);
        for _ in 0..4 {
            p.tick(50);
        }
    }
    let stats = |p: &Pair| {
        p.leech
            .runner
            .channel_stats(p.leech.peer, p.leech.swarm)
            .unwrap()
    };
    let before = stats(&p).inbound;
    p.leech
        .runner
        .handle_frame(p.leech.peer, p.now, FrameRead::default(), &held)
        .unwrap();
    let after = stats(&p).inbound;
    assert_eq!(after.invalid_data, 0, "{after:?}");
    assert!(after.stale_data > before.stale_data, "{after:?}");
    assert!(after.stale_bytes > before.stale_bytes, "{after:?}");
    assert_eq!(after.new_bytes, before.new_bytes, "{after:?}");
}

fn hybrid() -> SwarmOptions {
    SwarmOptions {
        push_mode: PushMode::Hybrid,
        ..options()
    }
}

/// Pull only: the seed still answers STREAM_REQUEST, with pushes that carry
/// no time.
fn pull() -> SwarmOptions {
    SwarmOptions {
        push_mode: PushMode::Off,
        ..options()
    }
}

/// A hybrid transfer: pulled at first, pushed once the leech subscribes
/// (the seed's allocation is pinned to it). Returns the pair and the tap
/// events of the seed and the leech.
fn tapped_transfer(tap: bool) -> (Pair, Vec<TapEvent>, Vec<TapEvent>) {
    let mut p = Pair::with(hybrid(), hybrid());
    p.seed
        .runner
        .legacy_mut()
        .unwrap()
        .pin_seed_allocation(p.seed.swarm, Some(vec![vec![p.seed.peer]]))
        .unwrap();
    let level = if tap { TapLevel::All } else { TapLevel::Off };
    p.seed.runner.set_tap(level);
    p.leech.runner.set_tap(level);
    let (mut seed, mut leech) = (Vec::new(), Vec::new());
    let mut step = |p: &mut Pair, ms: i64| {
        p.tick(ms);
        p.seed.runner.drain_tap(|e| seed.push(e));
        p.leech.runner.drain_tap(|e| leech.push(e));
    };
    step(&mut p, 100);
    p.write(2);
    for _ in 0..10 {
        step(&mut p, 50);
    }
    p.leech
        .runner
        .legacy_mut()
        .unwrap()
        .request_stream(p.leech.peer, p.leech.swarm, 0, Bin(0))
        .unwrap();
    for _ in 0..10 {
        p.write(1);
        for _ in 0..5 {
            step(&mut p, 50);
        }
    }
    (p, seed, leech)
}

#[test]
fn the_capacity_hint_bounds_the_measured_capacity() {
    let mut p = Pair::with(hybrid(), hybrid());
    for _ in 0..15 {
        p.write(1);
        p.tick(100);
    }
    let capacity = |p: &Pair| {
        p.seed
            .runner
            .legacy()
            .unwrap()
            .push_stats(p.seed.swarm)
            .unwrap()
            .upload_capacity
    };
    let measured = capacity(&p);
    assert!(measured > 1000, "{measured}");
    p.seed.runner.set_upload_capacity(Some(1000));
    p.tick(100);
    assert_eq!(capacity(&p), 1000);
    p.seed.runner.set_upload_capacity(None);
    p.tick(100);
    assert!(capacity(&p) > 1000);
}

/// Asserts the runner's readings of the upload in `swarm` are the legacy
/// scheduler's there ([`PushStats`]).
fn readings_match_push_stats(runner: &Runner, swarm: SwarmKey) {
    let push = runner.legacy().unwrap().push_stats(swarm);
    if let Some(p) = push.as_ref().filter(|p| p.mode != PushMode::Hybrid) {
        let read = (p.upload_rate, p.upload_busy_permille, p.upload_capacity);
        assert_eq!((read, p.upload_queue_delay), ((0, 0, 0), None));
    }
    let push = push
        .filter(|p| p.mode == PushMode::Hybrid)
        .map(|p| UplinkReadings {
            rate: p.upload_rate,
            busy_permille: p.upload_busy_permille,
            capacity: p.upload_capacity,
            queue_delay: p.upload_queue_delay,
        });
    assert_eq!(runner.uplink_readings(swarm), push);
}

/// Every swarm's readings are its scheduler's, a pull swarm's beside one that
/// pushes.
#[test]
fn a_swarms_uplink_readings_are_its_schedulers() {
    let mut p = Pair::with(hybrid(), hybrid());
    let key = strims_crypto::key_from_seed(&[5; 32]);
    let (mut writer, swarm) = Writer::new(
        WriterOptions {
            swarm_options: pull(),
            key: key.clone(),
        },
        p.now,
    )
    .unwrap();
    let ss = p.seed.runner.add_swarm(swarm);
    let ls = p
        .leech
        .runner
        .add_swarm(Swarm::new(SwarmId::new(&key.public), pull()).unwrap());
    let check = |p: &Pair| {
        for (n, other) in [(&p.seed, ss), (&p.leech, ls)] {
            readings_match_push_stats(&n.runner, n.swarm);
            readings_match_push_stats(&n.runner, other);
        }
    };
    check(&p);
    for i in 0..30 {
        if i == 5 {
            p.seed
                .runner
                .run_swarm(p.seed.peer, ss, 3, 4, p.now)
                .unwrap();
            p.leech
                .runner
                .run_swarm(p.leech.peer, ls, 4, 3, p.now)
                .unwrap();
            check(&p);
        }
        p.write(1);
        p.seed
            .runner
            .write(ss, &mut writer, p.now, &[i as u8; MUNRO])
            .unwrap();
        check(&p);
        p.pump().unwrap();
        check(&p);
        p.tick(100);
        check(&p);
        if i == 10 {
            p.seed.runner.set_upload_capacity(Some(5000));
            check(&p);
        }
        if i == 20 {
            p.seed.runner.set_upload_meter(UploadMeterKind::Uplink);
            check(&p);
        }
    }
    let readings = |p: &Pair, swarm| p.seed.runner.uplink_readings(swarm).unwrap();
    assert!(readings(&p, p.seed.swarm).rate > 0);
    assert_eq!(p.seed.runner.uplink_readings(ss), None);
    p.seed.runner.stop_swarm(p.seed.peer, p.seed.swarm);
    assert_eq!(p.seed.runner.uplink_readings(p.seed.swarm), None);
    p.tick(100);
    check(&p);
    p.seed
        .runner
        .run_swarm(p.seed.peer, p.seed.swarm, 1, 2, p.now)
        .unwrap();
    check(&p);

    let mut p = Pair::with(pull(), pull());
    p.seed.runner.set_upload_capacity(Some(5000));
    p.write(1);
    p.pump().unwrap();
    p.tick(100);
    assert_eq!(p.seed.runner.uplink_readings(p.seed.swarm), None);
    readings_match_push_stats(&p.seed.runner, p.seed.swarm);
    readings_match_push_stats(&p.leech.runner, p.leech.swarm);
}

#[test]
fn a_told_capacity_of_nothing_is_the_reading() {
    // The test meter's reading is what the driver says, above what was
    // measured or 0, which the other meters drop.
    let mut p = Pair::with(hybrid(), hybrid());
    p.seed.runner.set_upload_meter(UploadMeterKind::Told);
    for _ in 0..15 {
        p.write(1);
        p.tick(100);
    }
    let capacity = |p: &Pair| {
        p.seed
            .runner
            .legacy()
            .unwrap()
            .push_stats(p.seed.swarm)
            .unwrap()
            .upload_capacity
    };
    assert_eq!(capacity(&p), 0);
    for told in [1_000_000_000, 1000, 0, 7_000_000] {
        p.seed.runner.set_upload_capacity(Some(told));
        assert_eq!(capacity(&p), told);
        p.write(1);
        p.tick(100);
        assert_eq!(capacity(&p), told);
        let info = p.seed.runner.upload.info(p.now);
        assert_eq!(info.hint, Some(told));
        assert_eq!(info.capacity(), Some(told as f64));
    }
}

#[test]
fn a_known_capacity_takes_effect_at_once() {
    // Between ticks, a hint the driver sets or clears is the capacity at
    // once, and so is the measurement it leaves.
    let mut p = Pair::with(hybrid(), hybrid());
    for _ in 0..15 {
        p.write(1);
        p.tick(100);
    }
    let capacity = |p: &Pair| {
        p.seed
            .runner
            .legacy()
            .unwrap()
            .push_stats(p.seed.swarm)
            .unwrap()
            .upload_capacity
    };
    let measured = capacity(&p);
    assert!(measured > 1000, "{measured}");
    p.seed.runner.set_upload_capacity(Some(1000));
    assert_eq!(capacity(&p), 1000);
    p.seed.runner.set_upload_capacity(Some(0));
    assert_eq!(capacity(&p), measured);
    p.seed.runner.set_upload_capacity(Some(1000));
    p.seed.runner.set_upload_capacity(None);
    assert_eq!(capacity(&p), measured);
}

#[test]
fn a_seeds_shares_follow_its_subscribers_at_once() {
    // A hybrid seed whose uplink shares follow its pushes weighs a
    // subscriber in the call that admitted or lost it, not at the next
    // update.
    let seed = SwarmOptions {
        seed: crate::SeedPolicy {
            allocation: crate::SeedAllocation::Admission,
            qos: crate::SeedQos::ByAllocation,
        },
        ..hybrid()
    };
    let mut p = Pair::with(seed, hybrid());
    for _ in 0..15 {
        p.write(1);
        p.tick(100);
    }
    // The leech asked for the stream before the seed had stored a span to
    // cost it by, and holds it by the unmeasured rule.
    let weight = |p: &Pair| p.seed.runner.peer_qos_weight(p.seed.peer);
    assert_eq!(weight(&p), Some(MAX_PEER_QOS_WEIGHT));

    // The leech's cancel goes out at its next tick; the seed only reads it.
    p.leech
        .runner
        .legacy_mut()
        .unwrap()
        .cancel_stream(p.leech.peer, p.leech.swarm, 0)
        .unwrap();
    p.now += Duration::from_millis(100);
    p.leech.runner.handle_timeout(p.now);
    p.pump().unwrap();
    assert_eq!(weight(&p), Some(MIN_PEER_QOS_WEIGHT));
    while p.seed.runner.poll_event().is_some() {}

    p.leech
        .runner
        .legacy_mut()
        .unwrap()
        .request_stream(p.leech.peer, p.leech.swarm, 0, Bin(0))
        .unwrap();
    p.pump().unwrap();
    assert_eq!(weight(&p), Some(MAX_PEER_QOS_WEIGHT));
    let mut events = Vec::new();
    while let Some(e) = p.seed.runner.poll_event() {
        events.push(e);
    }
    assert!(
        events.contains(&Event::QosWeight {
            peer: p.seed.peer,
            weight: MAX_PEER_QOS_WEIGHT
        }),
        "{events:?}"
    );
}

#[test]
fn the_tap_changes_no_frame() {
    let (off, seed, leech) = tapped_transfer(false);
    assert!(seed.is_empty() && leech.is_empty());
    let (on, _, _) = tapped_transfer(true);
    assert_eq!(off.frames, on.frames);
}

#[test]
fn the_tap_gives_request_rounds_and_upload_readings() {
    let (_, seed, leech) = tapped_transfer(true);
    let rounds: Vec<_> = leech
        .iter()
        .filter_map(|e| match e.kind {
            TapKind::RequestRound(r) => Some(r),
            _ => None,
        })
        .collect();
    assert!(!rounds.is_empty());
    for r in &rounds {
        assert!(r.requested > 0 && r.requested <= r.candidates, "{r:?}");
        assert!(r.requested <= r.room && r.requested <= r.fit, "{r:?}");
    }
    let uploads: Vec<_> = seed
        .iter()
        .filter_map(|e| match e.kind {
            TapKind::Upload(u) => Some(u),
            _ => None,
        })
        .collect();
    assert!(uploads.iter().any(|u| u.rate > 0), "{uploads:?}");
    // A reading is reported when it changes.
    assert!(uploads.windows(2).all(|w| w[0] != w[1]), "{uploads:?}");
}

#[test]
fn the_tap_tells_pushes_from_answers() {
    let (mut p, seed, leech) = tapped_transfer(true);
    let (mut pushed, mut answered) = (0, 0);
    for e in &seed {
        if let TapKind::DataSent { bin, push, .. } = e.kind {
            assert_eq!((e.swarm, e.peer), (Some(p.seed.swarm), Some(p.seed.peer)));
            if push {
                pushed += bin.base_length();
            } else {
                answered += bin.base_length();
            }
        }
    }
    let stats = p
        .seed
        .runner
        .legacy()
        .unwrap()
        .swarm_stats(p.seed.swarm)
        .unwrap();
    assert!(pushed > 0 && answered > 0, "{pushed} {answered}");
    assert_eq!(pushed, stats.pushed_chunks);
    assert_eq!(pushed + answered, stats.chunks_sent);
    assert!(
        seed.iter()
            .any(|e| matches!(e.kind, TapKind::Admitted { stream: 0, .. }))
    );
    let hits = leech
        .iter()
        .filter(|e| matches!(e.kind, TapKind::PushHit { .. }))
        .count();
    assert!(hits > 0);

    // channel and peer lifecycle
    p.leech.runner.remove_peer(p.leech.peer);
    let mut gone = Vec::new();
    p.leech.runner.drain_tap(|e| gone.push(e.kind));
    assert_eq!(gone, [TapKind::ChannelClosed, TapKind::PeerRemoved]);
    let peer = p.leech.runner.add_peer(b"again", p.now);
    p.leech
        .runner
        .run_swarm(peer, p.leech.swarm, 7, 8, p.now)
        .unwrap();
    let mut back = Vec::new();
    p.leech.runner.drain_tap(|e| back.push((e.peer, e.kind)));
    assert_eq!(
        back,
        [
            (Some(peer), TapKind::PeerAdded),
            (
                Some(peer),
                TapKind::ChannelOpened {
                    channel: 7,
                    peer_channel: 8
                }
            ),
        ]
    );
    assert_eq!(p.leech.runner.channels().count(), 1);
    assert_eq!(
        p.leech.runner.peers().map(|(_, id)| id).collect::<Vec<_>>(),
        [&b"again"[..]]
    );
}

#[test]
fn a_path_sample_reaches_every_swarm_the_peer_shares() {
    // Each adaptive seed ranks its holders by it; the request controllers
    // take pings alone.
    let seed = SwarmOptions {
        scheduling_method: crate::SchedulingMethod::SEED,
        seed: crate::SeedPolicy {
            allocation: crate::SeedAllocation::Adaptive,
            qos: crate::SeedQos::ByAllocation,
        },
        ..hybrid()
    };
    let mut r = Runner::new(det_rng(1));
    let peer = r.add_peer(b"peer", t(0));
    let swarms: Vec<SwarmKey> = (1..3u8)
        .map(|i| {
            let s = r.add_swarm(Swarm::new(SwarmId::new(&[i; 32]), seed.clone()).unwrap());
            r.run_swarm(peer, s, u64::from(i), u64::from(i), t(0))
                .unwrap();
            s
        })
        .collect();
    r.on_path_sample(
        peer,
        PathSample {
            at: t(10),
            rtt: Duration::from_millis(30),
        },
    );
    for s in swarms {
        let a = r.legacy().unwrap().seed_allocation(s, t(10)).unwrap();
        let n = a.neighbours.iter().find(|n| n.peer == peer).unwrap();
        assert_eq!(n.min_rtt, Some(Duration::from_millis(30)));
        let c = r.legacy().unwrap().channel_stats(peer, s).unwrap();
        assert_eq!(c.rtt_mean, Duration::ZERO);
    }
}

/// A link that read `rate` B/s over a `base_ms` round trip, its latest
/// round trip `latest_ms` and its recent least `recent_ms`.
fn link(rate: u64, base_ms: i64, latest_ms: i64, recent_ms: i64) -> PathReading {
    PathReading {
        samples: 5,
        at: t(1000),
        rtt: Duration::from_millis(latest_ms),
        base: Some(Duration::from_millis(base_ms)),
        recent_min: Some(Duration::from_millis(recent_ms)),
        in_flight: 16 * 1024,
        rate: Some(rate),
        queued: None,
        written_since: 0,
    }
}

#[test]
fn a_link_that_carries_a_small_window_under_a_queue_holds_its_data_back() {
    let ms = Duration::from_millis;
    // The node's best links carry 12.8 and 11.2 kB windows.
    let best = [
        window(Some(link(400_000, 32, 32, 32))),
        window(Some(link(350_000, 32, 32, 32))),
    ];
    let slow = link(50_000, 32, 700, 200);
    assert!(holds_back(Some(slow), HELD_SPAN, best));
    assert!(!holds_back(Some(slow), HELD_SPAN - ms(1), best));
    // A queue on its latest round trip or its recent ones will do; with
    // neither, its peer takes little.
    assert!(holds_back(Some(link(50_000, 32, 82, 32)), HELD_SPAN, best));
    assert!(holds_back(Some(link(50_000, 32, 32, 82)), HELD_SPAN, best));
    assert!(!holds_back(Some(link(50_000, 32, 81, 81)), HELD_SPAN, best));
    // A far link carries as large a window at a lower rate.
    assert!(!holds_back(
        Some(link(100_000, 140, 400, 200)),
        HELD_SPAN,
        best
    ));
    assert!(!holds_back(
        Some(link(200_000, 32, 700, 200)),
        HELD_SPAN,
        best
    ));
    // The best link is judged against the second.
    assert!(!holds_back(
        Some(link(400_000, 32, 700, 200)),
        HELD_SPAN,
        best
    ));
    // Without a reading or a base, none.
    assert!(!holds_back(None, HELD_SPAN, best));
    let mut no_base = slow;
    no_base.base = None;
    assert!(!holds_back(Some(no_base), HELD_SPAN, best));
}

/// A hybrid runner whose peers' links read `links`, with a push queued
/// from 1 s to 3 s for the peers at `queued`; its busy fraction at 3 s,
/// and its budget's.
fn busy_with(links: &[PathReading], queued: &[usize]) -> (f64, f64) {
    let mut r = Runner::new(det_rng(1));
    let key = strims_crypto::key_from_seed(&[4; 32]);
    let swarm = r.add_swarm(Swarm::new(SwarmId::new(&key.public), hybrid()).unwrap());
    let peers: Vec<PeerKey> = (0..links.len())
        .map(|i| r.add_peer(&[b'p', i as u8], t(0)))
        .collect();
    for (&p, &l) in peers.iter().zip(links) {
        r.set_peer_path(p, Some(l));
    }
    for &i in queued {
        r.legacy_mut()
            .unwrap()
            .queued_peer_mut(peers[i])
            .unwrap()
            .queue_mut(PeerPriority::High)
            .push(swarm, Bin::new(0, 0), t(1000));
    }
    for ms in [1000, 1500, 3000] {
        r.observe_upload(t(ms));
    }
    let info = r.upload.info(t(3000));
    (info.busy, info.budget_busy.unwrap())
}

#[test]
fn data_queued_only_for_links_that_hold_it_back_leaves_the_budgets_busy_time() {
    let fast = link(400_000, 32, 32, 32);
    let slow = link(50_000, 32, 700, 200);
    // The slow link's data counts for its first HELD_SPAN only.
    let (busy, budget) = busy_with(&[fast, fast, slow], &[2]);
    assert!(
        busy > 0.95 && (0.2..0.3).contains(&budget),
        "{busy} {budget}"
    );
    // Data waiting for a link that carries counts.
    let (busy, budget) = busy_with(&[fast, fast, slow], &[1, 2]);
    assert!(busy > 0.95 && budget > 0.95, "{busy} {budget}");
    // Links that all carry little wait on the uplink.
    let (busy, budget) = busy_with(&[slow, slow, slow], &[2]);
    assert!(busy > 0.95 && budget > 0.95, "{busy} {budget}");
}

/// A hybrid seed and `n` leeches wired back to back with instant
/// delivery, as in [`Pair`], whose frames move only when a test asks.
struct Star {
    seed: Runner,
    swarm: SwarmKey,
    writer: Writer,
    /// The seed's key for each leech.
    peers: Vec<PeerKey>,
    leeches: Vec<Node>,
    now: Time,
    written: u64,
}

impl Star {
    fn new(n: usize) -> Star {
        let key = strims_crypto::key_from_seed(&[4; 32]);
        let (writer, swarm) = Writer::new(
            WriterOptions {
                swarm_options: hybrid(),
                key: key.clone(),
            },
            t(0),
        )
        .unwrap();
        let mut seed = Runner::new(det_rng(1));
        let ss = seed.add_swarm(swarm);
        let (mut peers, mut leeches) = (Vec::new(), Vec::new());
        for i in 0..n {
            let sp = seed.add_peer(&[b'l', i as u8], t(0));
            seed.run_swarm(sp, ss, 1, 2, t(0)).unwrap();
            let swarm = Swarm::new(SwarmId::new(&key.public), hybrid()).unwrap();
            let reader = swarm.reader();
            let mut runner = Runner::new(det_rng(2 + i as u64));
            let ls = runner.add_swarm(swarm);
            let lp = runner.add_peer(b"seed", t(0));
            runner.run_swarm(lp, ls, 2, 1, t(0)).unwrap();
            peers.push(sp);
            leeches.push(Node {
                runner,
                swarm: ls,
                peer: lp,
                reader,
            });
        }
        Star {
            seed,
            swarm: ss,
            writer,
            peers,
            leeches,
            now: t(0),
            written: 0,
        }
    }

    /// Frames from the seed to leech `i`, while the seed has them.
    fn down(&mut self, i: usize) -> Vec<Vec<u8>> {
        let mut buf = vec![0u8; MTU];
        let mut out = Vec::new();
        let peer = self.peers[i];
        while self.seed.wants_transmit(peer) {
            let n = self.seed.poll_transmit(peer, self.now, &mut buf);
            if n == 0 {
                break;
            }
            let l = &mut self.leeches[i];
            l.runner
                .handle_frame(l.peer, self.now, FrameRead::default(), &buf[..n])
                .unwrap();
            out.push(buf[..n].to_vec());
        }
        out
    }

    /// Frames from leech `i` to the seed; returns how many.
    fn up(&mut self, i: usize) -> usize {
        let mut buf = vec![0u8; MTU];
        let mut frames = 0;
        let l = &mut self.leeches[i];
        while l.runner.wants_transmit(l.peer) {
            let n = l.runner.poll_transmit(l.peer, self.now, &mut buf);
            if n == 0 {
                break;
            }
            self.seed
                .handle_frame(self.peers[i], self.now, FrameRead::default(), &buf[..n])
                .unwrap();
            frames += 1;
        }
        frames
    }

    fn pump(&mut self) {
        loop {
            let mut moved = 0;
            for i in 0..self.leeches.len() {
                moved += self.up(i) + self.down(i).len();
            }
            if moved == 0 {
                return;
            }
        }
    }

    fn tick(&mut self, ms: i64) {
        self.now += Duration::from_millis(ms);
        self.seed.handle_timeout(self.now);
        for l in &mut self.leeches {
            l.runner.handle_timeout(self.now);
        }
        self.pump();
    }

    fn write(&mut self, munros: usize) {
        for _ in 0..munros {
            let data: Vec<u8> = (self.written..self.written + MUNRO as u64)
                .map(byte)
                .collect();
            self.seed
                .write(self.swarm, &mut self.writer, self.now, &data)
                .unwrap();
            self.written += MUNRO as u64;
        }
    }

    /// The chunks of data in `frames`.
    fn data(&self, frames: &[Vec<u8>]) -> u64 {
        let cfg = self.seed.swarm(self.swarm).unwrap().reader_config();
        frames
            .iter()
            .flat_map(|f| crate::codec::FrameReader::new(f).flatten())
            .flat_map(|(_, payload)| crate::codec::Reader::new(cfg, payload).flatten())
            .map(|m| match m {
                crate::codec::Message::Data(d) => d.bin.base_length(),
                _ => 0,
            })
            .sum()
    }

    /// Leech 0 holds every stream from the seed, the others pull.
    fn subscribe_first(&mut self) {
        self.seed
            .legacy_mut()
            .unwrap()
            .pin_seed_allocation(self.swarm, Some(vec![vec![self.peers[0]]]))
            .unwrap();
        self.tick(100);
        self.tick(100);
        let l = &mut self.leeches[0];
        l.runner
            .legacy_mut()
            .unwrap()
            .request_stream(l.peer, l.swarm, 0, Bin(0))
            .unwrap();
        self.pump();
        self.write(1);
        for _ in 0..5 {
            self.tick(100);
        }
        assert!(
            self.seed
                .legacy()
                .unwrap()
                .swarm_stats(self.swarm)
                .unwrap()
                .pushed_chunks
                > 0,
            "no pushes"
        );
    }
}

/// The answer gate: no answer goes while a push waits for a peer whose
/// link takes data, and the answers' peer is woken once the pushes drain.
#[test]
fn answers_wait_while_a_push_waits() {
    let mut s = Star::new(2);
    s.subscribe_first();
    // A munro: pushes for leech 0, HAVEs and then requests from leech 1.
    s.write(1);
    let haves = s.down(1);
    assert_eq!(s.data(&haves), 0);
    assert!(s.up(1) > 0);
    let held = s.down(1);
    assert_eq!(s.data(&held), 0, "an answer went ahead of a push");
    assert!(!s.seed.wants_transmit(s.peers[1]));
    assert_eq!(s.seed.legacy().unwrap().held_len(), 1);
    // The pushes go; the answers follow.
    s.now += Duration::from_millis(100);
    s.seed.handle_timeout(s.now);
    let pushed = s.down(0);
    assert!(s.data(&pushed) > 0);
    assert!(s.seed.wants_transmit(s.peers[1]));
    let answered = s.down(1);
    assert!(s.data(&answered) > 0);
}

/// The answer gate's exception: a peer whose pushes haven't drained in
/// [`BLOCKED_SPAN`] (a link that doesn't take data) holds no answer back.
#[test]
fn a_blocked_link_holds_no_answer_back() {
    let mut s = Star::new(2);
    s.subscribe_first();
    s.write(1);
    s.down(1);
    s.up(1);
    let held = s.down(1);
    assert_eq!(s.data(&held), 0);
    // Leech 0 takes nothing for longer than the span.
    s.now += BLOCKED_SPAN + Duration::from_millis(1);
    s.seed.handle_timeout(s.now);
    assert!(s.seed.wants_transmit(s.peers[1]));
    let answered = s.down(1);
    assert!(s.data(&answered) > 0);
}

/// A leech that joins `munros` munros into the stream (1 KiB chunks, 64 a
/// munro, a 1024 chunk window) and reads from its first read position.
fn joined_late(kind: SwarmControllerKind, o: SwarmOptions, munros: usize) -> Pair {
    let mut p = Pair::made(kind, o.clone(), o, |_| {});
    p.write(munros);
    for _ in 0..4 {
        p.tick(50);
    }
    let first = p.read().unwrap();
    assert!(!first.is_empty(), "the leech reads from its first position");
    p
}

impl Pair {
    fn rewind(&mut self, offset: u64) -> Result<Rewind, RewindError> {
        let n = &mut self.leech;
        let r = n.runner.rewind(n.swarm, &mut n.reader, offset, self.now);
        while n.runner.poll_event().is_some() {}
        r
    }

    /// The stream offset of the leech's tail.
    fn leech_tail(&self) -> u64 {
        let s = self.leech.runner.swarm(self.leech.swarm).unwrap();
        s.store().tail().base_offset() * s.store().chunk_size() as u64
    }

    /// True if the seed, under the legacy controller, heard the leech
    /// announce the chunk at `offset`.
    fn seed_heard(&self, offset: u64) -> bool {
        let legacy = self.seed.runner.legacy().unwrap();
        let c = legacy.scheduler_of(self.seed.swarm).unwrap().channels[&self.seed.peer]
            .peer_have_bins
            .clone();
        c.filled_at(Bin(offset / 1024 * 2))
    }
}

/// A leech moves its reader back three munros behind its first read
/// position: the chunks come from the seed, and the reader reads exactly
/// the stream from the offset's chunk on. Under the legacy controller the
/// leech never announces them.
fn rewind_fetches(kind: SwarmControllerKind) {
    for o in [options(), hybrid()] {
        let mut p = joined_late(kind, o.clone(), 6);
        let tail = p.leech_tail();
        assert!(tail >= 5 * MUNRO as u64, "{tail}");
        let k = tail - 3 * MUNRO as u64 + 100;
        let at = k - k % 1024;
        assert_eq!(p.rewind(k), Ok(Rewind::Pending), "{:?}", o.push_mode);
        assert_eq!(p.leech_tail(), tail, "the tail stays until it is whole");
        let mut done = None;
        for _ in 0..40 {
            p.tick(50);
            if let Rewind::Done(r) = p.rewind(k).unwrap() {
                done = Some(r);
                break;
            }
        }
        assert_eq!(done, Some(at), "{:?}", o.push_mode);
        // The backlog may start at the chunk's unit: the legacy
        // controller's starts at the chunk.
        match kind == LEGACY {
            true => assert_eq!(p.leech_tail(), at),
            false => assert!(p.leech_tail() <= at, "{} past {at}", p.leech_tail()),
        }
        p.write(2);
        for _ in 0..8 {
            p.tick(50);
        }
        let got = p.read().unwrap();
        assert_eq!(got.len() as u64, p.written - at);
        assert!(
            got.iter()
                .enumerate()
                .all(|(i, &b)| b == byte(at + i as u64)),
            "the stream from the chunk on"
        );
        if p.seed.runner.legacy().is_some() {
            for off in (at..tail).step_by(1024) {
                assert!(!p.seed_heard(off), "announced backlog chunk at {off}");
            }
            assert!(p.seed_heard(p.written - 1));
        }
        assert_eq!(p.rewind(at), Ok(Rewind::Done(at)), "within the window");
        if o.push_mode == PushMode::Hybrid
            && let Some(legacy) = p.leech.runner.legacy()
        {
            let s = legacy.push_stats(p.leech.swarm).unwrap();
            assert_eq!(s.unsolicited, 0, "backlog answers are answers");
        }
    }
}

#[test]
fn a_rewind_fetches_the_chunks_before_the_tail() {
    rewind_fetches(LEGACY);
}

impl Pair {
    /// Writes `n` bytes, less than a munro, and signs the munro early: its
    /// chunks past the data are data-less. Returns the offset after the
    /// data.
    fn write_early(&mut self, n: u64) -> u64 {
        let data: Vec<u8> = (self.written..self.written + n).map(byte).collect();
        let end = self.written + n;
        let s = &mut self.seed;
        s.runner
            .write(s.swarm, &mut self.writer, self.now, &data)
            .unwrap();
        self.written = s
            .runner
            .flush_writer(s.swarm, &mut self.writer, self.now)
            .unwrap();
        end
    }
}

/// A munro signed early goes to a leech as the bytes written: its chunk in
/// progress without the zeros after them, its data-less chunks not at all.
fn early_signed_munro(kind: SwarmControllerKind) {
    for o in [options(), hybrid()] {
        let mut p = Pair::made(kind, o.clone(), o.clone(), |_| {});
        // 10 chunks and 100 bytes of the 11th
        let end = p.write_early(10 * 1024 + 100);
        for _ in 0..8 {
            p.tick(50);
        }
        assert!(!p.read().unwrap().is_empty());
        let cfg = p.seed.runner.swarm(p.seed.swarm).unwrap().reader_config();
        let data: Vec<(Bin, usize, u64)> = p
            .frames
            .iter()
            .flat_map(|f| crate::codec::FrameReader::new(f).flatten())
            .flat_map(|(_, payload)| crate::codec::Reader::new(cfg, payload).flatten())
            .filter_map(|m| match m {
                crate::codec::Message::Data(d) => Some((d.bin, d.data.len(), d.zeros)),
                _ => None,
            })
            .collect();
        // the stream's own trailing zeros are left out with the padding
        let written: Vec<u8> = (10 * 1024..end).map(byte).collect();
        let kept = written.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
        let partial: Vec<_> = data.iter().filter(|d| d.0.contains(Bin(20))).collect();
        assert_eq!(
            partial,
            vec![&(Bin(20), kept, 1024 - kept as u64)],
            "{:?}",
            o.push_mode
        );
        assert!(
            data.iter().all(|d| d.0.base_right() <= Bin(20)),
            "{:?}: {data:?}",
            o.push_mode
        );
    }
}

#[test]
fn an_early_signed_munro_sends_only_what_was_written() {
    early_signed_munro(LEGACY);
}

/// A leech moves back into munros signed early, to a chunk with data and
/// to a data-less one, which no peer sends or announces: that backlog
/// starts at the chunk's munro, whose chunks of data bring the rest. The
/// reader reads the stream from the chunk on, zeros past each munro's
/// data.
fn rewind_into_early_signed_munros(kind: SwarmControllerKind) {
    for o in [options(), hybrid()] {
        for dataless in [false, true] {
            let mut p = Pair::made(kind, o.clone(), o.clone(), |_| {});
            let ends: Vec<u64> = (0..8).map(|_| p.write_early(10 * 1024 + 100)).collect();
            for _ in 0..4 {
                p.tick(50);
            }
            assert!(!p.read().unwrap().is_empty());
            let tail = p.leech_tail();
            let m = tail / MUNRO as u64 - 3;
            let base = m * MUNRO as u64;
            let k = base
                + if dataless {
                    30 * 1024 + 7
                } else {
                    5 * 1024 + 100
                };
            let at = k - k % 1024;
            let case = format!("{:?} data-less {dataless}", o.push_mode);
            let mut done = None;
            for _ in 0..40 {
                if let Rewind::Done(r) = p.rewind(k).unwrap() {
                    done = Some(r);
                    break;
                }
                p.tick(50);
            }
            assert_eq!(done, Some(at), "{case}");
            assert_eq!(p.leech_tail(), if dataless { base } else { at }, "{case}");
            let got = p.read().unwrap();
            assert_eq!(got.len() as u64, p.written - at, "{case}");
            let want = |o: u64| {
                let end = ends[(o / MUNRO as u64) as usize];
                if o < end { byte(o) } else { 0 }
            };
            assert!(
                got.iter()
                    .enumerate()
                    .all(|(i, &b)| b == want(at + i as u64)),
                "{case}: the stream from the chunk on"
            );
        }
    }
}

#[test]
fn a_rewind_into_early_signed_munros_reads_their_dataless_chunks_as_zeros() {
    rewind_into_early_signed_munros(LEGACY);
}

/// A rewind further back than the window reaches, or past the reader's
/// position, is refused, and reading goes on as before.
fn rewind_out_of_reach(kind: SwarmControllerKind) {
    let mut p = joined_late(kind, options(), 20);
    let tail = p.leech_tail();
    let pos = p.leech.reader.position();
    assert_eq!(p.rewind(pos + 1), Err(RewindError::Ahead));
    // a window behind the newest chunk: either error holds, and the legacy
    // controller gives the first
    let e = p.rewind(tail - 1024 * 1024);
    match kind == LEGACY {
        true => assert_eq!(e, Err(RewindError::OutsideWindow)),
        false => assert!(
            matches!(
                e,
                Err(RewindError::OutsideWindow | RewindError::Unavailable)
            ),
            "{e:?}"
        ),
    }
    // inside the ring, below where the legacy controller asks the seed for
    // anything
    if kind == LEGACY {
        assert_eq!(p.rewind(tail - 1000 * 1024), Err(RewindError::Unavailable));
    }
    assert_eq!(p.leech.reader.position(), pos);
    p.write(1);
    for _ in 0..4 {
        p.tick(50);
    }
    let got = p.read().unwrap();
    assert_eq!(pos + got.len() as u64, p.written);
    assert!(
        got.iter()
            .enumerate()
            .all(|(i, &b)| b == byte(pos + i as u64))
    );
}

#[test]
fn a_rewind_out_of_reach_is_refused_and_reading_goes_on() {
    rewind_out_of_reach(LEGACY);
}

/// Readers share a backlog; one further back extends it; a cancelled
/// backlog stops and a later rewind opens it again.
fn shared_backlog(kind: SwarmControllerKind) {
    let mut p = joined_late(kind, options(), 6);
    let tail = p.leech_tail();
    let mut other = p.leech.runner.swarm(p.leech.swarm).unwrap().reader();
    let k = tail - 2 * MUNRO as u64;
    assert_eq!(p.rewind(k), Ok(Rewind::Pending));
    let n = &mut p.leech;
    let swarm = n.runner.swarm(n.swarm).unwrap();
    assert!(other.offset(swarm.store()).is_ok());
    assert_eq!(
        n.runner.rewind(n.swarm, &mut other, k + 4096, p.now),
        Ok(Rewind::Pending),
        "shares the backlog"
    );
    let backlog = |p: &Pair| {
        let s = p.leech.runner.swarm(p.leech.swarm).unwrap();
        s.store().backlog()
    };
    let to = backlog(&p).unwrap().1;
    p.leech.runner.cancel_rewind(p.leech.swarm, p.now);
    assert_eq!(backlog(&p), None);
    p.tick(50);
    assert_eq!(p.leech_tail(), tail, "nothing came back");
    assert_eq!(p.rewind(k - MUNRO as u64), Ok(Rewind::Pending));
    // From the chunk, or its unit's start: the legacy controller's from the
    // chunk.
    let from = Bin((k - MUNRO as u64) / 1024 * 2);
    match kind == LEGACY {
        true => assert_eq!(backlog(&p), Some((from, to))),
        false => assert!(
            backlog(&p).is_some_and(|(f, t)| f <= from && t == to),
            "{:?}",
            backlog(&p)
        ),
    }
    for _ in 0..40 {
        p.tick(50);
    }
    let n = &mut p.leech;
    assert_eq!(
        n.runner.rewind(n.swarm, &mut other, k + 4096, p.now),
        Ok(Rewind::Done(k + 4096))
    );
}

#[test]
fn readers_share_a_backlog_and_a_cancel_stops_it() {
    shared_backlog(LEGACY);
}

/// The last channel closing ends a backlog: nothing fetches it.
fn backlog_ends_with_the_last_channel(kind: SwarmControllerKind) {
    let mut p = joined_late(kind, options(), 6);
    let k = p.leech_tail() - MUNRO as u64;
    assert_eq!(p.rewind(k), Ok(Rewind::Pending));
    p.leech.runner.stop_swarm(p.leech.peer, p.leech.swarm);
    let events: Vec<Event> = core::iter::from_fn(|| p.leech.runner.poll_event()).collect();
    assert!(events.contains(&Event::Readable(p.leech.swarm)));
    assert_eq!(p.rewind(k), Err(RewindError::Unavailable));
}

#[test]
fn a_backlog_ends_with_the_last_channel() {
    backlog_ends_with_the_last_channel(LEGACY);
}

/// A short hybrid transfer to one subscriber, three seconds of it.
fn pace_pair() -> Pair {
    let mut p = Pair::with(hybrid(), hybrid());
    p.tick(100);
    for _ in 0..30 {
        p.write(1);
        p.tick(50);
        p.tick(50);
    }
    p
}

/// Whether any of the pair's frames carries a HAVE_PACE.
fn has_pace(p: &Pair) -> bool {
    let cfg = p.leech.runner.swarm(p.leech.swarm).unwrap().reader_config();
    p.frames.iter().any(|f| {
        FrameReader::new(f)
            .filter_map(Result::ok)
            .any(|(_, payload)| {
                Reader::new(cfg, payload).any(|m| matches!(m, Ok(Message::HavePace(_))))
            })
    })
}

#[test]
fn a_seed_asks_its_viewer_for_lazy_haves_then_prompt_ones_once_it_pushes() {
    let p = pace_pair();
    assert!(has_pace(&p));
    let st = p
        .seed
        .runner
        .legacy()
        .unwrap()
        .push_stats(p.seed.swarm)
        .unwrap();
    assert_eq!(st.children, 1);
    assert_eq!((st.pace_channels, st.have_lazy_out), (1, 0));
    let st = p
        .leech
        .runner
        .legacy()
        .unwrap()
        .push_stats(p.leech.swarm)
        .unwrap();
    assert_eq!((st.have_lazy_out, st.have_lazy_in), (0, 0));
}

// --- PUSH_READ ---------------------------------------------------------------

/// A hybrid pair whose seed pushes `streams` streams to the leech, and
/// whether each end exchanges PUSH_READs.
fn read_pair(streams: u16, seed: bool, leech: bool) -> Pair {
    let o = || SwarmOptions {
        stream_count: usize::from(streams),
        ..hybrid()
    };
    let mut p = Pair::with(o(), o());
    p.seed.runner.set_push_read(seed);
    p.leech.runner.set_push_read(leech);
    let pin = vec![vec![p.seed.peer]; usize::from(streams)];
    p.seed
        .runner
        .legacy_mut()
        .unwrap()
        .pin_seed_allocation(p.seed.swarm, Some(pin))
        .unwrap();
    p.tick(100);
    for s in 0..streams {
        let start = Bin(2 * u64::from(s));
        p.leech
            .runner
            .legacy_mut()
            .unwrap()
            .request_stream(p.leech.peer, p.leech.swarm, s, start)
            .unwrap();
    }
    p.tick(100);
    p
}

/// A munro pushed to the leech, and 100 ms of ticks.
fn pushed_one(p: &mut Pair) {
    p.write(1);
    for _ in 0..5 {
        p.tick(20);
    }
}

/// Twenty munros pushed to the leech, 20 ms between ticks.
fn pushed_munros(p: &mut Pair) {
    for _ in 0..20 {
        pushed_one(p);
    }
}

/// The PUSH_READs in `frames`.
fn push_reads_in(p: &Pair, frames: &[Vec<u8>]) -> Vec<PushRead> {
    let cfg = p.leech.runner.swarm(p.leech.swarm).unwrap().reader_config();
    let mut out = vec![];
    for f in frames {
        for (_, payload) in FrameReader::new(f).map(Result::unwrap) {
            out.extend(Reader::new(cfg, payload).filter_map(|m| match m {
                Ok(Message::PushRead(m)) => Some(m),
                _ => None,
            }));
        }
    }
    out
}

/// `m` from the leech to the seed, as a frame of its own.
fn push_read_frame(p: &mut Pair, m: PushRead) {
    let mut frame = vec![0u8; 256];
    let mut cw = ChannelWriter::new(&mut frame, 1);
    cw.write(&Message::PushRead(m)).unwrap();
    let n = cw.finish();
    p.seed
        .runner
        .handle_frame(p.seed.peer, p.now, FrameRead::default(), &frame[..n])
        .unwrap();
}

/// What the leech claims of unit `n` (64 chunks).
fn claim(n: u64) -> PushRead {
    PushRead {
        older: None,
        newest: PushReadUnit {
            bin: Bin::new(6, n),
            bytes: u64::MAX,
            span: 5_000,
        },
    }
}

#[test]
fn a_child_tells_its_parent_how_it_read_the_pushes() {
    let mut p = read_pair(2, true, true);
    pushed_munros(&mut p);
    let stats = |n: &Node| n.runner.channel_stats(n.peer, n.swarm).unwrap();
    let (seed, leech) = (stats(&p.seed), stats(&p.leech));
    assert!(leech.outbound.push_read > 5, "{leech:?}");
    // From the child to the parent alone, and it arrives.
    assert_eq!(seed.inbound.push_read, leech.outbound.push_read);
    assert_eq!((seed.outbound.push_read, leech.inbound.push_read), (0, 0));
    assert_eq!((seed.inbound.rejected, leech.inbound.rejected), (0, 0));
    assert!(leech.outbound.push_read_bytes > 0);

    // The parent takes each, no more than its 16 latest, and in order.
    let reports = p.seed.runner.take_push_reads();
    assert!((1..=16).contains(&reports.len()), "{}", reports.len());
    assert_eq!(p.seed.runner.take_push_reads(), vec![]);
    assert_eq!(p.leech.runner.take_push_reads(), vec![]);
    let units: Vec<ReadUnit> = reports
        .iter()
        .flat_map(|r| r.units.into_iter().flatten())
        .collect();
    assert!(units.len() > 5, "{units:?}");
    assert!(units.windows(2).all(|w| w[0].bin < w[1].bin), "{units:?}");
    for r in &reports {
        assert_eq!((r.peer, r.swarm), (p.seed.peer, p.seed.swarm));
        assert!(r.at <= p.now);
    }
    for u in &units {
        // A munro's chunks, 64 of 1 KiB, and their integrity and headers.
        assert!((64 * 1024..80 * 1024).contains(&u.bytes), "{u:?}");
        assert!(u.span <= Duration::from_millis(100), "{u:?}");
    }
}

/// The runner tells of the stamps its frames came with: a unit whose frames
/// were read in pieces spans from the first's first byte, however they are
/// handed over.
#[test]
fn a_push_read_tells_of_the_reads_stamps() {
    let run = |split: Duration| {
        let mut p = read_pair(2, true, true);
        p.split = split;
        pushed_munros(&mut p);
        let reports = p.seed.runner.take_push_reads();
        reports
            .iter()
            .flat_map(|r| r.units.into_iter().flatten())
            .collect::<Vec<_>>()
    };
    let split = Duration::from_micros(7_250);
    let (whole, cut) = (run(Duration::ZERO), run(split));
    assert!(whole.len() > 5, "{whole:?}");
    let want: Vec<ReadUnit> = whole
        .iter()
        .map(|&u| ReadUnit {
            span: u.span + split,
            ..u
        })
        .collect();
    assert_eq!(cut, want);
}

#[test]
fn a_push_read_goes_at_most_once_a_tick() {
    let mut p = read_pair(2, true, true);
    let mut sent = BTreeMap::new();
    for i in 0..200 {
        if i % 2 == 0 {
            p.write(1);
        }
        let before = p.frames.len();
        p.tick(20);
        let n = push_reads_in(&p, &p.frames[before..]).len();
        // The runner ticks every 100 ms from its first clock.
        let epoch = (p.now - t(0)).as_millis() / 100;
        *sent.entry(epoch).or_insert(0) += n;
    }
    let total: usize = sent.values().sum();
    assert!(total > 20, "{sent:?}");
    assert!(sent.values().all(|&n| n <= 1), "{sent:?}");
}

#[test]
fn a_child_of_one_stream_sends_no_push_read() {
    let mut p = read_pair(1, true, true);
    pushed_munros(&mut p);
    let s = p
        .leech
        .runner
        .channel_stats(p.leech.peer, p.leech.swarm)
        .unwrap();
    assert!(s.inbound.data > 1000, "{s:?}");
    assert_eq!(s.outbound.push_read, 0);
}

#[test]
fn push_reads_go_only_while_they_are_on() {
    let run = |on: bool| {
        let mut p = read_pair(2, on, on);
        pushed_munros(&mut p);
        let n = push_reads_in(&p, &p.frames).len();
        (p.frames, n)
    };
    let (off, reads) = run(false);
    assert_eq!(reads, 0);
    let (again, _) = run(false);
    assert_eq!(off, again);
    let (on, reads) = run(true);
    assert!(reads > 5);
    assert_ne!(off, on);
}

#[test]
fn turned_off_a_node_sends_no_push_read_and_keeps_none() {
    let mut p = read_pair(2, true, true);
    pushed_munros(&mut p);
    p.leech.runner.set_push_read(false);
    p.seed.runner.set_push_read(false);
    let before = p.frames.len();
    pushed_munros(&mut p);
    assert!(p.frames.len() > before);
    assert_eq!(push_reads_in(&p, &p.frames[before..]).len(), 0);
    assert_eq!(p.seed.runner.take_push_reads(), vec![]);
}

#[test]
fn a_push_read_from_a_peer_the_node_pushes_nothing_is_refused() {
    let mut p = Pair::with(hybrid(), hybrid());
    p.seed.runner.set_push_read(true);
    p.tick(100);
    let rejected = |p: &Pair| {
        let s = p.seed.runner.channel_stats(p.seed.peer, p.seed.swarm);
        s.unwrap().inbound.rejected
    };
    for (n, want) in [(0, 1), (0, 2), (1, 3)] {
        push_read_frame(&mut p, claim(n));
        assert_eq!(rejected(&p), want);
    }
    assert_eq!(p.seed.runner.take_push_reads(), vec![]);
    // Off, it is dropped and not counted.
    p.seed.runner.set_push_read(false);
    push_read_frame(&mut p, claim(1));
    assert_eq!(rejected(&p), 3);
}

#[test]
fn a_childs_claims_are_held_to_what_the_node_pushed() {
    // The seed takes PUSH_READs, its leech sends none: the claims are ours.
    let mut p = read_pair(2, true, false);
    pushed_munros(&mut p);
    let rejected = |p: &Pair| {
        let s = p.seed.runner.channel_stats(p.seed.peer, p.seed.swarm);
        s.unwrap().inbound.rejected
    };
    // Units it never pushed.
    let claims = [5_000, 1_000_000].map(claim);
    for m in claims {
        push_read_frame(&mut p, m);
    }
    assert_eq!(p.seed.runner.take_push_reads(), vec![]);
    // One it did, with the bytes it pushed: it counts headers too.
    push_read_frame(&mut p, claim(19));
    let r = p.seed.runner.take_push_reads();
    assert_eq!(r.len(), 1);
    let u = r[0].units[0].unwrap();
    assert_eq!((u.bin, r[0].units[1]), (Bin::new(6, 19), None));
    assert!((64 * 1024..80 * 1024).contains(&u.bytes), "{u:?}");
    assert_eq!(u.span, Duration::from_millis(5));
    // The same claim again, and one before it, get nothing.
    for m in [claim(19), claim(18)] {
        push_read_frame(&mut p, m);
        assert_eq!(p.seed.runner.take_push_reads(), vec![]);
    }
    assert_eq!(rejected(&p), 0);
}

#[test]
fn a_flood_of_push_reads_leaves_bounded_state() {
    let mut p = read_pair(2, true, false);
    pushed_munros(&mut p);
    let queue = |p: &Pair| p.seed.runner.core.peers[p.seed.peer].push_reads.len();
    let mut most = 0;
    for round in 0..40u64 {
        for i in 0..50 {
            // Every claim there is, of units it pushed and of none.
            push_read_frame(&mut p, claim((round * 50 + i) % 25));
            push_read_frame(&mut p, claim(u64::MAX >> 8));
            most = most.max(queue(&p));
            assert!(queue(&p) <= 16, "{}", queue(&p));
        }
        p.now += Duration::from_millis(10);
    }
    let reports = p.seed.runner.take_push_reads();
    assert!(most > 0 && reports.len() <= 16, "{most} {reports:?}");
}

/// A flood whose every claim could be taken is taken at the rate: a burst of
/// 8, then one a tick.
#[test]
fn a_flood_of_claims_that_could_all_be_taken_is_taken_at_the_rate() {
    let mut p = read_pair(2, true, false);
    for _ in 0..2 {
        pushed_munros(&mut p);
    }
    let start = p.now;
    let (mut next, mut taken) = (0, 0);
    let mut at = vec![];
    for _ in 0..60 {
        for _ in 0..20 {
            push_read_frame(&mut p, claim(next));
            // Bounded by the driver's drains, not by the cap of what waits.
            let n = p.seed.runner.take_push_reads().len();
            assert!(n <= 1);
            next += n as u64;
            taken += n;
            at.extend((0..n).map(|_| p.now));
        }
        p.now += Duration::from_millis(10);
    }
    let ticks = (p.now - start).as_millis() as usize / 100;
    assert_eq!((taken, ticks), (8 + 5, 6));
    assert_eq!(at.iter().filter(|&&t| t == start).count(), 8);
    // No two after the burst are closer than a tick.
    let after: Vec<_> = at[8..].to_vec();
    assert!(
        after
            .windows(2)
            .all(|w| w[1] - w[0] >= Duration::from_millis(100)),
        "{after:?}"
    );
}

/// A link of two swarms takes reports of each, of units of the same numbers,
/// which the swarm alone tells apart.
#[test]
fn two_swarms_of_a_link_report_units_of_the_same_numbers_apart() {
    let mut p = read_pair(2, true, true);
    let options = || SwarmOptions {
        stream_count: 2,
        ..hybrid()
    };
    let key = strims_crypto::key_from_seed(&[5; 32]);
    let (mut writer, swarm) = Writer::new(
        WriterOptions {
            swarm_options: options(),
            key: key.clone(),
        },
        p.now,
    )
    .unwrap();
    let ss = p.seed.runner.add_swarm(swarm);
    let swarm = Swarm::new(SwarmId::new(&key.public), options()).unwrap();
    let ls = p.leech.runner.add_swarm(swarm);
    p.seed
        .runner
        .run_swarm(p.seed.peer, ss, 3, 4, p.now)
        .unwrap();
    p.leech
        .runner
        .run_swarm(p.leech.peer, ls, 4, 3, p.now)
        .unwrap();
    p.seed
        .runner
        .legacy_mut()
        .unwrap()
        .pin_seed_allocation(ss, Some(vec![vec![p.seed.peer]; 2]))
        .unwrap();
    p.tick(100);
    for s in 0..2 {
        p.leech
            .runner
            .legacy_mut()
            .unwrap()
            .request_stream(p.leech.peer, ls, s, Bin(2 * u64::from(s)))
            .unwrap();
    }
    p.tick(100);
    let data: Vec<u8> = (0..MUNRO as u64).map(byte).collect();
    let mut reports = vec![];
    for _ in 0..20 {
        p.write(1);
        p.seed.runner.write(ss, &mut writer, p.now, &data).unwrap();
        for _ in 0..5 {
            p.tick(20);
            reports.extend(p.seed.runner.take_push_reads());
        }
    }
    let of = |key: SwarmKey| -> Vec<u32> {
        reports
            .iter()
            .filter(|r| r.swarm == key)
            .flat_map(|r| r.report().units.iter().map(|u| u.unit).collect::<Vec<_>>())
            .collect()
    };
    let (one, two) = (of(p.seed.swarm), of(ss));
    assert!(one.len() > 5 && two.len() > 5, "{one:?} {two:?}");
    let both = one.iter().filter(|u| two.contains(u)).count();
    assert!(both > 5, "{one:?} {two:?}");
    // By link and swarm every unit is one's, by link and number alone two
    // swarms' are one.
    let by_swarm: BTreeMap<(SwarmKey, u32), u32> = reports
        .iter()
        .flat_map(|r| {
            let units = r.report().units;
            units.into_iter().map(move |u| ((r.swarm, u.unit), u.bytes))
        })
        .collect();
    assert_eq!(by_swarm.len(), one.len() + two.len());
}

// --- the uplink meter --------------------------------------------------------

/// A hybrid pair whose ends exchange PUSH_READs and take `kind` for their
/// upload meter, the seed allocating by its own measurements, and whose leech
/// subscribed to both streams. Their driver reads what their links hold.
fn metered_pair(kind: UploadMeterKind) -> Pair {
    metered_pair_of(kind, true)
}

/// [`metered_pair`], whose driver reads what the links hold or doesn't.
fn metered_pair_of(kind: UploadMeterKind, reads_unsent: bool) -> Pair {
    metered_pair_set(kind, reads_unsent, |_| {})
}

/// [`metered_pair_of`], each runner `set` up before anything is added to it.
fn metered_pair_set(kind: UploadMeterKind, reads_unsent: bool, set: impl Fn(&mut Runner)) -> Pair {
    let o = || SwarmOptions {
        stream_count: 2,
        ..hybrid()
    };
    let mut p = Pair::built(o(), o(), set);
    for n in [&mut p.seed, &mut p.leech] {
        n.runner.set_push_read(true);
        n.runner.set_reads_unsent(reads_unsent);
        n.runner.set_upload_meter(kind);
    }
    p.tick(100);
    for s in 0..2 {
        let start = Bin(2 * u64::from(s));
        p.leech
            .runner
            .legacy_mut()
            .unwrap()
            .request_stream(p.leech.peer, p.leech.swarm, s, start)
            .unwrap();
    }
    p.tick(100);
    p
}

/// What a reading of the seed's meter would read of what came by `p.now`.
fn metered_inputs(p: &mut Pair) -> crate::uplink_meter::program::Inputs {
    let load = crate::uplink_meter::node::SeedLoad {
        copies: 1,
        copy_rate: 0.0,
        lowered: false,
        elapsed: Duration::ZERO,
    };
    let m = p.seed.runner.upload.uplink().unwrap();
    m.inputs(p.now + Duration::from_millis(10), &load)
}

/// The capacity the seed's schedulers are told its uplink meter or its carried
/// meter reads; `None` of the busy time's too.
fn driven(p: &mut Pair) -> Option<f64> {
    match p.seed.runner.upload.info(p.now).reading {
        CapacityReading::Uplink(u) => u.capacity,
        CapacityReading::Carried(c) => c.capacity,
        CapacityReading::Busy(_) => None,
    }
}

/// The seed's uplink meter's last reading, blind or not.
fn last_reading(p: &mut Pair) -> Option<f64> {
    p.seed.runner.upload.uplink().and_then(|m| m.last())
}

/// The bytes of the seed's frames since the frame `from`, headers included.
fn seeds_bytes(p: &Pair, from: usize) -> f64 {
    // The leech's channels are its 2 and, of a second swarm, 4.
    let ours = |f: &&Vec<u8>| FrameReader::new(f).any(|x| x.unwrap().0.channel % 2 == 0);
    let frames = p.frames[from..].iter().filter(ours);
    frames
        .map(|f| f.len() as f64 + FRAME_HEADER_LEN as f64)
        .sum()
}

/// A node's swarm, by what it does in it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Does {
    /// Seeds it and allocates its copies.
    Allocates,
    /// Seeds it and admits.
    Admits,
    /// Watches it and relays.
    Relays,
    /// Seeds or watches it, which only pulls.
    SeedsPull,
    PullsPull,
}

impl Does {
    const ALL: [Does; 5] = [
        Does::Allocates,
        Does::Admits,
        Does::Relays,
        Does::SeedsPull,
        Does::PullsPull,
    ];

    fn pushes(self) -> bool {
        matches!(self, Does::Allocates | Does::Admits | Does::Relays)
    }

    /// Adds such a swarm, of the key `n`.
    fn add(self, r: &mut Runner, n: u8) -> SwarmKey {
        let key = strims_crypto::key_from_seed(&[n; 32]);
        let mut swarm_options = if self.pushes() {
            hybrid()
        } else {
            SwarmOptions {
                push_mode: PushMode::Off,
                ..options()
            }
        };
        if self == Does::Admits {
            swarm_options.seed = crate::SeedPolicy {
                allocation: crate::SeedAllocation::Admission,
                ..Default::default()
            };
        }
        let swarm = match self {
            Does::Relays | Does::PullsPull => {
                Swarm::new(SwarmId::new(&key.public), swarm_options).unwrap()
            }
            _ => {
                let options = WriterOptions { swarm_options, key };
                Writer::new(options, t(0)).unwrap().1
            }
        };
        r.add_swarm(swarm)
    }
}

/// The meter that a node of these swarms has.
fn reads_uplink(swarms: &[Does]) -> bool {
    let pushed: Vec<_> = swarms.iter().filter(|d| d.pushes()).collect();
    pushed == [&Does::Allocates]
}

/// A node has the uplink meter while its one hybrid swarm is one it seeds and
/// allocates, and the busy time's otherwise: whatever order its swarms came in,
/// with no pin's say, and at `Main` the busy time's. At `Carried` it has the
/// carried meter whatever its swarms, from the kind on.
#[test]
fn a_nodes_role_picks_its_meter() {
    use UploadMeterKind::{Carried, Main, Uplink};
    let mut sets: Vec<Vec<Does>> = vec![vec![]];
    for a in Does::ALL {
        sets.push(vec![a]);
        for b in Does::ALL {
            sets.push(vec![a, b]);
            sets.extend(Does::ALL.map(|c| vec![a, b, c]));
        }
    }
    let mut uplinks = 0;
    for set in &sets {
        for (kind, first) in [
            (Main, true),
            (Uplink, true),
            (Uplink, false),
            (Carried, true),
            (Carried, false),
        ] {
            let mut r = Runner::new(det_rng(1));
            r.set_reads_unsent(true);
            // The kind before the swarms or after.
            if first {
                r.set_upload_meter(kind);
            }
            // What was made by each swarm, each meter in place of the other.
            let mut had = false;
            let mut made = (1, 0);
            for (i, does) in set.iter().enumerate() {
                let key = does.add(&mut r, i as u8 + 1);
                let uplink = first && kind == Uplink && reads_uplink(&set[..=i]);
                assert_eq!(r.runs_uplink_meter(), uplink, "{kind:?} {set:?}");
                if uplink != had {
                    let (busy, uplinks) = &mut made;
                    *if uplink { uplinks } else { busy } += 1;
                }
                had = uplink;
                assert_eq!(r.upload.uses().0, made, "{kind:?} {set:?}");
                let carried = first && kind == Carried;
                assert_eq!(r.runs_carried_meter(), carried, "{kind:?} {set:?}");
                assert_eq!(r.upload.carried_made(), u64::from(carried));
                // A pin says nothing of it.
                r.legacy_mut()
                    .unwrap()
                    .pin_seed_allocation(key, Some(vec![vec![]]))
                    .unwrap();
                assert_eq!(r.runs_uplink_meter(), uplink, "{kind:?} {set:?}");
                assert_eq!(r.upload.uses().0, made, "{kind:?} {set:?}");
            }
            if !first {
                r.set_upload_meter(kind);
            }
            let uplink = kind == Uplink && reads_uplink(set);
            assert_eq!(r.runs_uplink_meter(), uplink, "{kind:?} {set:?}");
            assert_eq!(r.runs_carried_meter(), kind == Carried, "{kind:?} {set:?}");
            assert_eq!(r.upload.carried_made(), u64::from(kind == Carried));
            uplinks += usize::from(uplink);
            r.set_upload_meter(Main);
            assert!(!r.runs_uplink_meter() && !r.runs_carried_meter());
            match kind {
                Main => assert_eq!(r.upload.uses().0, (1, 0)),
                Carried => assert_eq!(r.upload.uses().0, (2, 0)),
                _ => {}
            }
        }
    }
    // Of one swarm that allocates, and of one beside those that pull.
    assert_eq!(uplinks, 2 * (1 + 4 + 3 * 4));
}

/// A node's meter changes as its swarms come and go, and with its kind, each
/// time to a new one, and only where the pick falls on the other: to an uplink
/// meter again a while after.
#[test]
fn a_nodes_meter_is_picked_again_as_its_swarms_come_and_go() {
    use UploadMeterKind::{Main, Uplink};
    let mut r = Runner::new(det_rng(1));
    r.set_reads_unsent(true);
    r.set_upload_meter(Uplink);
    let first = Does::Allocates.add(&mut r, 1);
    let is = |r: &Runner, uplink, made| {
        assert_eq!((r.runs_uplink_meter(), r.upload.uses().0), (uplink, made));
    };
    let mut now = t(0);
    r.handle_timeout(now);
    let mut after = |r: &mut Runner, d| {
        now += d;
        r.handle_timeout(now);
    };
    is(&r, true, (1, 1));
    let pulled = Does::PullsPull.add(&mut r, 2);
    r.set_upload_meter(Uplink);
    is(&r, true, (1, 1));
    // A second that pushes, whatever it is, and a third.
    for (n, does) in [Does::Allocates, Does::Admits, Does::Relays]
        .into_iter()
        .enumerate()
    {
        let n = n as u64;
        let second = does.add(&mut r, 3);
        is(&r, false, (2 + n, 1 + n));
        let third = Does::Relays.add(&mut r, 4);
        r.remove_swarm(third);
        is(&r, false, (2 + n, 1 + n));
        after(&mut r, RETURN_AFTER);
        is(&r, false, (2 + n, 1 + n));
        r.remove_swarm(second);
        is(&r, false, (2 + n, 1 + n));
        after(&mut r, RETURN_AFTER - TICK_INTERVAL);
        is(&r, false, (2 + n, 1 + n));
        after(&mut r, TICK_INTERVAL);
        is(&r, true, (2 + n, 2 + n));
    }
    // It is the one that is left that says.
    let relayed = Does::Relays.add(&mut r, 5);
    r.remove_swarm(first);
    r.remove_swarm(pulled);
    is(&r, false, (5, 4));
    r.remove_swarm(relayed);
    is(&r, false, (5, 4));
    // A seed that comes once none is left has no budget a young meter could
    // hold, and takes the uplink meter at once.
    Does::Allocates.add(&mut r, 6);
    is(&r, true, (5, 5));
    r.set_upload_meter(Main);
    is(&r, false, (6, 5));
    r.set_upload_meter(Main);
    is(&r, false, (6, 5));
    r.set_upload_meter(Uplink);
    is(&r, true, (6, 6));
}

/// A runner has one meter and feeds that alone, and what it says of its
/// capacity is that meter's.
#[test]
fn a_runner_feeds_its_one_meter() {
    use UploadMeterKind::{Carried, Main, Uplink};
    for kind in [Main, Uplink, Carried] {
        let mut p = metered_pair(kind);
        let mut left = 0;
        for _ in 0..40 {
            pushed_one(&mut p);
            for n in [&mut p.seed, &mut p.leech] {
                n.runner.set_peer_unsent(n.peer, Some(0), p.now);
            }
            left += p.seed.runner.take_push_reads().len();
        }
        // The viewer's is the busy time's, or the carried meter as the seed's,
        // and another was never there.
        let carried = u64::from(kind == Carried);
        for (n, uplinks) in [(&p.seed, u64::from(kind == Uplink)), (&p.leech, 0)] {
            let (made, uses) = n.runner.upload.uses();
            assert!(made == (1, uplinks) && uses > 40, "{made:?} {uses}");
            assert_eq!(n.runner.upload.carried_made(), carried);
            assert_eq!(n.runner.runs_uplink_meter(), uplinks > 0);
            assert_eq!(n.runner.runs_carried_meter(), carried > 0);
        }
        // With no meter that takes them the reports are the driver's.
        assert_eq!(left > 5, kind == Main, "{left}");
        let stats = p
            .seed
            .runner
            .legacy()
            .unwrap()
            .push_stats(p.seed.swarm)
            .unwrap();
        assert!(stats.seed_budget > 0 && stats.seed_budget_capacity > 0);
        let read = p.seed.runner.upload.info(p.now);
        assert_eq!(stats.upload_capacity > 0, read.relay_capacity().is_some());
        if kind != Main {
            // The schedulers were told at the tick; nothing read since.
            let read = driven(&mut p).unwrap();
            assert_eq!(stats.upload_capacity, read as u64);
            assert_eq!(stats.seed_latest_floor_ms, None);
        }
    }
}

#[test]
fn the_uplink_meter_takes_every_byte_of_the_frames_and_the_childs_reports() {
    let mut p = metered_pair(UploadMeterKind::Uplink);
    pushed_munros(&mut p);
    let i = metered_inputs(&mut p);
    // The seed's frames carry the leech's channel, and each a header of 4.
    let bytes = |f: &Vec<u8>| f.len() as u64 + FRAME_HEADER_LEN;
    let from_seed = |f: &&Vec<u8>| FrameReader::new(f).any(|x| x.unwrap().0.channel == 2);
    let all: u64 = p.frames.iter().filter(from_seed).map(bytes).sum();
    assert_eq!(i.taken_10s, all as f64);
    // Most of them are pushes, whose units the leech reported: ten munros a
    // second, each of 64 KiB and its integrity and headers.
    let link = &i.links[0];
    assert_eq!((i.present, i.links.len()), (1.0, 1));
    assert!(link.push_1s > 0.9 * i.taken_2s / 2.0, "{i:?}");
    let units: Vec<_> = link.units.iter().filter(|u| u.bytes > 0.0).collect();
    assert!((4..=11).contains(&units.len()), "{units:?}");
    for u in units {
        assert!((65_536.0..80_000.0).contains(&u.bytes), "{u:?}");
        assert!((0.0..=0.1).contains(&u.read_span), "{u:?}");
    }
    // The meter takes the reports: those since its tick wait.
    assert!(p.seed.runner.take_push_reads().len() <= 1);
}

/// A kind set at runtime is another meter's, which has read nothing: the node
/// has none of the one before, nor any of it once that is set again. Its own
/// kind again changes nothing.
#[test]
fn another_kind_of_meter_starts_anew() {
    use UploadMeterKind::{Main, Uplink};
    let mut p = metered_pair(Uplink);
    pushed_munros(&mut p);
    let before = (metered_inputs(&mut p), driven(&mut p));
    assert!(before.1.is_some());
    p.seed.runner.set_upload_meter(Uplink);
    assert_eq!((metered_inputs(&mut p), driven(&mut p)), before);
    p.seed.runner.set_upload_meter(Main);
    assert_eq!((driven(&mut p), last_reading(&mut p)), (None, None));
    // The busy time's is there as soon as it is asked: the runner measures
    // what it goes by whichever meter it has. What its links delivered under
    // a queue, and what it wrote at its most, count from here.
    let read = p.seed.runner.upload.info(p.now);
    assert!(read.relay_capacity().is_some());
    let CapacityReading::Busy(m) = read.reading else {
        panic!("{read:?}");
    };
    assert_eq!((m.drained, m.written_peak), (None, read.rate as f64));
    pushed_munros(&mut p);
    pushed_munros(&mut p);
    let stats = p
        .seed
        .runner
        .legacy()
        .unwrap()
        .push_stats(p.seed.swarm)
        .unwrap();
    assert!(stats.seed_budget_capacity > 0 && stats.upload_capacity > 0);
    p.seed.runner.set_upload_meter(Uplink);
    assert_eq!((driven(&mut p), last_reading(&mut p)), (None, None));
    let i = metered_inputs(&mut p);
    assert_eq!((i.present, i.taken_10s), (1.0, 0.0));
    // Nothing read, its budget is of the copy in effect, of two streams, what
    // the other read of it being none of its own.
    assert!(stats.seed_budget > 2 && stats.seed_copies == 1, "{stats:?}");
    p.tick(1_000);
    let blind = p
        .seed
        .runner
        .legacy()
        .unwrap()
        .push_stats(p.seed.swarm)
        .unwrap();
    assert_eq!(blind.upload_capacity, 0);
    assert_eq!(
        (blind.seed_budget, blind.seed_budget_capacity),
        (2, stats.seed_budget_capacity)
    );
}

/// A node whose role changes has another meter, which starts blank, as another
/// kind's does: as a second swarm that pushes comes, which it only watches, and
/// as that goes. What the runner measures goes on.
#[test]
fn a_role_switch_starts_blank() {
    let mut p = metered_pair(UploadMeterKind::Uplink);
    pushed_munros(&mut p);
    pushed_munros(&mut p);
    let stats = |p: &Pair| {
        p.seed
            .runner
            .legacy()
            .unwrap()
            .push_stats(p.seed.swarm)
            .unwrap()
    };
    let read = driven(&mut p).unwrap();
    assert_eq!(stats(&p).upload_capacity, read as u64);
    assert!(stats(&p).seed_budget > 2, "{:?}", stats(&p));
    let rate = p.seed.runner.upload.info(p.now).rate;
    let second = Does::Relays.add(&mut p.seed.runner, 9);
    assert!(!p.seed.runner.runs_uplink_meter());
    // The schedulers are told at once, the budget is of the copy in effect, and
    // the busy time's has seen nothing but what is written now.
    let told = p.seed.runner.upload.info(p.now);
    let CapacityReading::Busy(m) = told.reading else {
        panic!("{told:?}");
    };
    assert_eq!((m.drained, m.written_peak), (None, rate as f64));
    assert_eq!((told.rate, m.latest_floor), (rate, None));
    assert_ne!(stats(&p).upload_capacity, read as u64);
    assert_eq!(stats(&p).seed_budget, 2);
    // A copy's streams go on.
    let subscribed = stats(&p).children;
    assert_eq!(subscribed, 2);
    pushed_munros(&mut p);
    pushed_munros(&mut p);
    assert!(stats(&p).upload_capacity > 0 && stats(&p).seed_budget > 2);
    assert_eq!(stats(&p).children, subscribed);
    // Its role is the uplink meter's again, and after a while its meter.
    p.seed.runner.remove_swarm(second);
    let back = p.now + RETURN_AFTER;
    while p.now < back {
        assert!(!p.seed.runner.runs_uplink_meter() && stats(&p).seed_budget > 2);
        p.tick(50);
    }
    assert!(p.seed.runner.runs_uplink_meter());
    // Nothing of before: neither a byte, a unit nor a reading, its budget of
    // the copy in effect again.
    assert_eq!(
        (driven(&mut p), last_reading(&mut p).is_some()),
        (None, true)
    );
    let i = metered_inputs(&mut p);
    assert_eq!((i.present, i.taken_10s, i.push_1s), (1.0, 0.0, 0.0));
    assert!(i.links[0].units.iter().all(|u| u.bytes == 0.0));
    assert_eq!((stats(&p).upload_capacity, stats(&p).seed_budget), (0, 2));
    // Blind so far, which a level or a report of its own pushes ends, and the
    // budget waits for what a first one waits for.
    let from = p.frames.len();
    let mut measured = None;
    for k in 0..40 {
        pushed_one(&mut p);
        if stats(&p).seed_budget > 2 {
            measured.get_or_insert(k);
        }
    }
    assert_eq!(stats(&p).upload_capacity, driven(&mut p).unwrap() as u64);
    assert!(metered_inputs(&mut p).taken_10s <= seeds_bytes(&p, from));
    assert_eq!(stats(&p).children, subscribed);
    // Two seconds of pushes of 100 ms each, and the check after.
    let measured = measured.unwrap();
    assert!((20..=31).contains(&measured), "{measured}");
}

/// A seed whose role flips more often than a budget waits for an uplink meter
/// measures it, and its copies follow what is read, by the busy time's meter from
/// the first flip on.
#[test]
fn a_seed_whose_role_flips_still_follows_its_budget() {
    for (period, phase) in [500, 1_500]
        .into_iter()
        .flat_map(|p| [0, 400, 650].map(|x| (p, x)))
    {
        let mut s = Star::new(4);
        s.seed.set_reads_unsent(true);
        s.seed.set_upload_meter(UploadMeterKind::Uplink);
        let (mut second, mut flips) = (None, 0);
        let (mut copies, mut budgets) = (Vec::new(), Vec::new());
        for k in 0..600i64 {
            // What its driver knows pays for a copy of 650 kB/s, from 10 s on
            // for two, and from 20 s on isn't there.
            match k {
                0 => s.seed.set_upload_capacity(Some(1_200_000)),
                200 => s.seed.set_upload_capacity(Some(2_200_000)),
                400 => s.seed.set_upload_capacity(None),
                _ => {}
            }
            if 50 * k > phase && (50 * k - phase) % period == 0 {
                flips += 1;
                second = match second {
                    None => Some(Does::Relays.add(&mut s.seed, 9)),
                    Some(second) => {
                        s.seed.remove_swarm(second);
                        None
                    }
                };
            }
            if k % 2 == 0 {
                s.write(1);
            }
            for &peer in &s.peers {
                s.seed.set_peer_unsent(peer, Some(0), s.now);
            }
            s.tick(50);
            let stats = s.seed.legacy().unwrap().push_stats(s.swarm).unwrap();
            budgets.push(stats.seed_budget);
            copies.push(stats.seed_copies);
        }
        let at = format!("{period} {phase}: {copies:?} {budgets:?}");
        assert!(flips >= 18 && s.seed.upload.uses().0 == (2, 1), "{at}");
        // Measured after the wait of a first one and the check past it, and
        // followed in two checks, with the window's steps.
        assert!(budgets[80..].iter().all(|&b| b > 0), "{at}");
        assert!(copies[80..200].iter().all(|&c| c == 1), "{at}");
        assert!(copies[240..400].iter().all(|&c| c == 2), "{at}");
        assert!(copies[440..].iter().all(|&c| c == 4), "{at}");
    }
}

/// Whatever a node's swarms, where its driver doesn't read every link it has the
/// uplink meter while its role is that one's and a link told it something
/// lately: a level, whose peer is still there.
#[test]
fn a_links_word_picks_the_meter_of_a_driver_that_cant_read_them() {
    use UploadMeterKind::{Main, Uplink};
    let mut sets: Vec<Vec<Does>> = Does::ALL.map(|a| vec![a]).to_vec();
    sets.push(vec![]);
    sets.extend(Does::ALL.map(|a| vec![a, Does::Allocates]));
    for set in sets {
        for kind in [Main, Uplink] {
            let mut r = Runner::new(det_rng(1));
            r.set_upload_meter(kind);
            for (i, does) in set.iter().enumerate() {
                does.add(&mut r, i as u8 + 1);
            }
            let role = kind == Uplink && reads_uplink(&set);
            let mut now = t(0);
            let peers = [b"a", b"b"].map(|id| r.add_peer(id, now));
            let mut tick = |r: &mut Runner, d| {
                now += d;
                r.handle_timeout(now);
                (r.runs_uplink_meter(), now)
            };
            assert_eq!(r.wants_unsent(), role, "{kind:?} {set:?}");
            let (_, now) = tick(&mut r, TICK_INTERVAL);
            // One that can't tell tells nothing, as one that isn't there.
            r.set_peer_unsent(peers[0], None, now);
            let gone = r.add_peer(b"c", now);
            r.remove_peer(gone);
            r.set_peer_unsent(gone, Some(0), now);
            assert!(!tick(&mut r, TICK_INTERVAL).0);
            r.set_peer_unsent(peers[0], Some(0), now);
            let (runs, now) = tick(&mut r, TICK_INTERVAL);
            assert_eq!((runs, r.wants_unsent()), (role, role), "{kind:?} {set:?}");
            // It has it for so long after the last word, and no longer.
            r.set_peer_unsent(peers[0], Some(0), now);
            assert_eq!(tick(&mut r, SENSED_FOR - TICK_INTERVAL).0, role);
            let (runs, mut now) = tick(&mut r, TICK_INTERVAL);
            assert!(!runs);
            // Another's word has it back, once it was there for a while.
            for k in 0..=10 {
                r.set_peer_unsent(peers[1], Some(0), now);
                let runs;
                (runs, now) = tick(&mut r, RETURN_AFTER / 10);
                assert_eq!(runs, role && k == 10, "{kind:?} {set:?} {k}");
            }
            // Its word goes with its peer.
            for peer in peers {
                r.remove_peer(peer);
            }
            assert!(!tick(&mut r, TICK_INTERVAL).0);
        }
    }
}

/// The driver's word changes the meter at once, each time for a new one.
#[test]
fn a_drivers_word_rebuilds_the_meter() {
    let mut p = metered_pair_of(UploadMeterKind::Uplink, false);
    let is = |p: &Pair, uplink, made| {
        let r = &p.seed.runner;
        assert_eq!((r.runs_uplink_meter(), r.upload.uses().0), (uplink, made));
    };
    is(&p, false, (1, 0));
    p.seed.runner.set_reads_unsent(true);
    is(&p, true, (1, 1));
    p.seed.runner.set_reads_unsent(true);
    is(&p, true, (1, 1));
    pushed_munros(&mut p);
    assert!(driven(&mut p).is_some());
    p.leech.runner.set_push_read(false);
    p.tick(100);
    p.tick(SENSED_FOR.as_millis());
    is(&p, true, (1, 1));
    p.seed.runner.set_reads_unsent(false);
    is(&p, false, (2, 1));
    p.seed.runner.set_reads_unsent(true);
    is(&p, true, (2, 2));
    assert_eq!((driven(&mut p), last_reading(&mut p)), (None, None));
    // The viewer's is the busy time's, whatever its driver reads.
    for reads in [true, false] {
        p.leech.runner.set_reads_unsent(reads);
        assert!(!p.leech.runner.runs_uplink_meter() && !p.leech.runner.wants_unsent());
    }
}

/// What a seed's schedulers are told, what it says of itself and its frames,
/// while its stream is pushed, of a driver that doesn't read its links and whose
/// child reports or doesn't.
fn untold(kind: UploadMeterKind, reports: bool, secs: usize) -> (Pair, Said) {
    let mut p = metered_pair_of(kind, false);
    p.leech.runner.set_push_read(reports);
    let (mut infos, mut stats) = (Vec::new(), Vec::new());
    for _ in 0..10 * secs {
        pushed_one(&mut p);
        let peer = p.seed.peer;
        p.seed.runner.set_peer_unsent(peer, None, p.now);
        infos.push(p.seed.runner.upload.info(p.now));
        stats.push(
            p.seed
                .runner
                .legacy()
                .unwrap()
                .push_stats(p.seed.swarm)
                .unwrap(),
        );
    }
    let frames = p.frames.clone();
    (p, (infos, stats, frames))
}

/// A seed that is told nothing has the busy time's meter, with every decision of
/// one of that kind: it has a capacity, and measures its budget by it.
#[test]
fn a_seed_that_is_told_nothing_is_as_one_of_the_busy_times_kind() {
    let (_, main) = untold(UploadMeterKind::Main, false, 5);
    let (p, uplink) = untold(UploadMeterKind::Uplink, false, 5);
    assert_eq!(uplink, main);
    assert!(!p.seed.runner.runs_uplink_meter() && p.seed.runner.wants_unsent());
    assert_eq!(p.seed.runner.upload.uses().0, (1, 0));
    let last = uplink.1.last().unwrap();
    assert!(last.seed_budget > 0 && last.upload_capacity > 0, "{last:?}");
}

/// Its child's first report has it take the uplink meter, at the next tick: a
/// new one, whose reading waits for a report of its own pushes, as its budget
/// does for two seconds of it. It loses it once the reports end.
#[test]
fn a_seeds_first_report_picks_the_uplink_meter() {
    let (mut p, (infos, stats, _)) = untold(UploadMeterKind::Uplink, true, 5);
    let first = infos.iter().position(UploadInfo::by_uplink).unwrap();
    assert!(first < 10, "{first}");
    assert!(
        infos[..first]
            .iter()
            .all(|i| i.capacity().is_some() || i.rate == 0)
    );
    assert!(infos[first..].iter().all(UploadInfo::by_uplink));
    assert_eq!(p.seed.runner.upload.uses().0, (1, 1));
    let read = infos.iter().position(|i| match i.reading {
        CapacityReading::Uplink(u) => u.capacity.is_some(),
        CapacityReading::Busy(_) | CapacityReading::Carried(_) => false,
    });
    let read = read.unwrap();
    assert!((first..first + 5).contains(&read), "{first} {read}");
    let measured = stats.iter().position(|s| s.seed_budget > 0).unwrap();
    assert!((first + 20..first + 32).contains(&measured), "{measured}");
    // Until it was blank its driver had the reports; from there it takes them.
    assert!(p.seed.runner.take_push_reads().len() <= 1);
    let busy = |p: &mut Pair| {
        let info = p.seed.runner.upload.info(p.now);
        assert_eq!(info.by_uplink(), p.seed.runner.runs_uplink_meter());
        !info.by_uplink()
    };
    p.leech.runner.set_push_read(false);
    p.tick(100);
    let last = p.now;
    while !busy(&mut p) {
        pushed_one(&mut p);
    }
    let told = p.now - last;
    assert!(
        told <= SENSED_FOR && told > SENSED_FOR - Duration::SECOND,
        "{told:?}"
    );
    assert_eq!(p.seed.runner.upload.uses().0, (2, 1));
    // With its budget of the copies in effect, measured again in a second.
    let stats = |p: &Pair| {
        p.seed
            .runner
            .legacy()
            .unwrap()
            .push_stats(p.seed.swarm)
            .unwrap()
    };
    assert_eq!(stats(&p).seed_budget, 2 * stats(&p).seed_copies);
    for _ in 0..11 {
        pushed_one(&mut p);
    }
    assert!(stats(&p).seed_budget > 2 && stats(&p).upload_capacity > 0);
}

#[test]
fn an_uplink_meter_started_under_way_counts_from_there() {
    let mut p = metered_pair(UploadMeterKind::Main);
    pushed_munros(&mut p);
    let from = p.frames.len();
    p.seed.runner.set_upload_meter(UploadMeterKind::Uplink);
    let i = metered_inputs(&mut p);
    assert_eq!((i.present, i.links.len(), i.taken_10s), (1.0, 1, 0.0));
    // The reports of before, which wait for its first tick, are of units it
    // has no record of. It reads, and with none that counts it is blind.
    p.tick(100);
    assert!(last_reading(&mut p).is_some());
    assert_eq!(driven(&mut p), None);
    let units = metered_inputs(&mut p).links[0].units;
    assert!(units.iter().all(|u| u.bytes == 0.0), "{units:?}");
    pushed_munros(&mut p);
    let i = metered_inputs(&mut p);
    assert_eq!(i.taken_10s, seeds_bytes(&p, from));
    let units = i.links[0].units.iter().filter(|u| u.bytes > 0.0);
    assert!(units.count() > 3, "{i:?}");
    assert!(driven(&mut p).is_some());
    assert_eq!(driven(&mut p), last_reading(&mut p));
}

/// An uplink meter's link with a level, and no report, isn't blind.
#[test]
fn a_level_is_enough_for_an_uplink_meter_to_read() {
    let mut p = metered_pair(UploadMeterKind::Uplink);
    p.leech.runner.set_push_read(false);
    pushed_munros(&mut p);
    assert!(last_reading(&mut p).is_some());
    assert_eq!(driven(&mut p), None);
    // Blind it has no reading, and the node says of none; its window alone
    // holds its copies.
    let blind = p
        .seed
        .runner
        .legacy()
        .unwrap()
        .push_stats(p.seed.swarm)
        .unwrap();
    assert_eq!((blind.upload_capacity, blind.seed_budget_capacity), (0, 0));
    assert_eq!((blind.seed_budget, blind.seed_copies), (0, 1));
    let peer = p.seed.peer;
    p.seed.runner.set_peer_unsent(peer, None, p.now);
    assert_eq!(driven(&mut p), None);
    p.seed.runner.set_peer_unsent(peer, Some(0), p.now);
    assert_eq!(driven(&mut p), last_reading(&mut p));
    // It has had one: a stretch without doesn't blind it, its going does.
    p.seed.runner.set_peer_unsent(peer, None, p.now);
    assert!(driven(&mut p).is_some());
    p.seed.runner.remove_peer(peer);
    assert!(last_reading(&mut p).is_some());
    assert_eq!(driven(&mut p), None);
}

/// What the meter takes of data that answers requests is no push: of a seed
/// that gives no copy every byte, and no unit. Nor does it read while the seed
/// is pinned, which leaves it no budget.
#[test]
fn the_uplink_meter_takes_answers_as_no_push() {
    let mut p = Pair::with(hybrid(), hybrid());
    p.seed.runner.set_push_read(true);
    p.seed.runner.set_reads_unsent(true);
    p.seed.runner.set_upload_meter(UploadMeterKind::Uplink);
    p.seed
        .runner
        .legacy_mut()
        .unwrap()
        .pin_seed_allocation(p.seed.swarm, Some(vec![vec![]]))
        .unwrap();
    p.tick(100);
    p.tick(100);
    p.seed
        .runner
        .set_peer_unsent(p.seed.peer, Some(1_000), p.now);
    pushed_munros(&mut p);
    let stats = p
        .seed
        .runner
        .legacy()
        .unwrap()
        .swarm_stats(p.seed.swarm)
        .unwrap();
    assert_eq!(stats.pushed_chunks, 0);
    let i = metered_inputs(&mut p);
    assert_eq!(i.taken_10s, seeds_bytes(&p, 0));
    // Ten munros a second, answered.
    assert!(i.taken_2s > 1.5 * 10.0 * MUNRO as f64, "{i:?}");
    assert_eq!((i.push_1s, i.links[0].push_1s), (0.0, 0.0));
    assert!(i.links[0].units.iter().all(|u| u.bytes == 0.0));
    assert_eq!((last_reading(&mut p), driven(&mut p)), (None, None));
    // With its budget its own again it reads.
    p.seed
        .runner
        .legacy_mut()
        .unwrap()
        .pin_seed_allocation(p.seed.swarm, None)
        .unwrap();
    p.tick(100);
    p.tick(100);
    assert!(driven(&mut p).is_some());
}

/// What a runner's schedulers are told of the upload at each step of a run,
/// with its frames and what it says of its swarms.
type Said = (Vec<UploadInfo>, Vec<PushStats>, Vec<Vec<u8>>);

/// A node of two swarms it seeds, by its own allocation, has the busy time's
/// meter, with every decision of a node of the other kind's: what its schedulers
/// are told, what it says of itself and its frames are the same.
#[test]
fn a_seed_of_two_swarms_is_as_one_of_the_busy_times_kind() {
    let two = || SwarmOptions {
        stream_count: 2,
        ..hybrid()
    };
    let run = |kind| -> Said {
        let mut p = metered_pair(kind);
        let key = strims_crypto::key_from_seed(&[5; 32]);
        let writer_options = WriterOptions {
            swarm_options: two(),
            key: key.clone(),
        };
        let (mut writer, swarm) = Writer::new(writer_options, p.now).unwrap();
        let ss = p.seed.runner.add_swarm(swarm);
        // Its meter of before has read nothing yet.
        p.frames.clear();
        let swarm = Swarm::new(SwarmId::new(&key.public), two()).unwrap();
        let ls = p.leech.runner.add_swarm(swarm);
        let (sp, lp) = (p.seed.peer, p.leech.peer);
        p.seed.runner.run_swarm(sp, ss, 3, 4, p.now).unwrap();
        p.leech.runner.run_swarm(lp, ls, 4, 3, p.now).unwrap();
        p.tick(100);
        for s in 0..2 {
            let start = Bin(2 * u64::from(s));
            p.leech
                .runner
                .legacy_mut()
                .unwrap()
                .request_stream(lp, ls, s, start)
                .unwrap();
        }
        p.tick(100);
        let data: Vec<u8> = (0..MUNRO as u64).map(byte).collect();
        let (mut infos, mut stats) = (Vec::new(), Vec::new());
        for _ in 0..40 {
            p.write(1);
            p.seed.runner.write(ss, &mut writer, p.now, &data).unwrap();
            for _ in 0..5 {
                p.tick(20);
                infos.push(p.seed.runner.upload.info(p.now));
                for k in [p.seed.swarm, ss] {
                    stats.push(p.seed.runner.legacy().unwrap().push_stats(k).unwrap());
                }
            }
        }
        assert!(!p.seed.runner.runs_uplink_meter());
        (infos, stats, p.frames)
    };
    let main = run(UploadMeterKind::Main);
    let s = main.1.last().unwrap();
    assert!(s.seed_budget > 0 && s.seed_budget_capacity > 0, "{s:?}");
    assert!(main.0.last().unwrap().capacity().is_some());
    assert_eq!(run(UploadMeterKind::Uplink), main);
}

/// A munro written at the seed, and 100 ms of the seed, the relay (`p`'s
/// leech, which knows the leaf as `rp`) and the leaf, whose
/// frames are among `p`'s.
fn relayed_one(p: &mut Pair, leaf: &mut Node, rp: PeerKey) {
    p.write(1);
    let lp = leaf.peer;
    let mut buf = vec![0u8; MTU];
    for _ in 0..5 {
        p.tick(20);
        leaf.runner.handle_timeout(p.now);
        p.leech.runner.set_peer_unsent(rp, Some(0), p.now);
        // Stamped apart, each frame by its own read.
        let mut at = p.now.unix_nanos();
        loop {
            let mut moved = false;
            for down in [true, false] {
                loop {
                    let (relay, end) = (&mut p.leech.runner, &mut leaf.runner);
                    let (from, fp, to, tp) = if down {
                        (relay, rp, end, lp)
                    } else {
                        (end, lp, relay, rp)
                    };
                    if !from.wants_transmit(fp) {
                        break;
                    }
                    let n = from.poll_transmit(fp, p.now, &mut buf);
                    if n == 0 {
                        break;
                    }
                    moved = true;
                    at += 100_000;
                    let read = FrameRead {
                        started: Some(Stamp::from_nanos(at)),
                        read: Some(Stamp::from_nanos(at)),
                        len: 4 + n,
                    };
                    to.handle_frame(tp, p.now, read, &buf[..n]).unwrap();
                    p.frames.push(buf[..n].to_vec());
                }
            }
            if !moved {
                break;
            }
        }
    }
}

/// A viewer that relays has the busy time's meter, and decides as one of that
/// kind does: what its schedulers are told of the upload, its subscribers, what
/// it says of itself and its frames are the same, its children's PUSH_READs its
/// driver's.
#[test]
fn a_relay_is_as_one_of_the_busy_times_kind() {
    let run = |kind| -> (Said, Vec<PushReadReport>) {
        // The seed is the same either way.
        let mut p = metered_pair(UploadMeterKind::Main);
        p.leech.runner.set_upload_meter(kind);
        // The relay stores a span to cost a child by before the leaf asks.
        for _ in 0..20 {
            p.write(1);
            p.tick(100);
        }
        let key = strims_crypto::key_from_seed(&[4; 32]);
        let options = SwarmOptions {
            stream_count: 2,
            ..hybrid()
        };
        let swarm = Swarm::new(SwarmId::new(&key.public), options).unwrap();
        let reader = swarm.reader();
        let mut runner = Runner::new(det_rng(9));
        runner.set_push_read(true);
        let ls = runner.add_swarm(swarm);
        let lp = runner.add_peer(b"relay", p.now);
        let mut leaf = Node {
            runner,
            swarm: ls,
            peer: lp,
            reader,
        };
        let rs = p.leech.swarm;
        let rp = p.leech.runner.add_peer(b"leaf", p.now);
        let mut links = vec![p.leech.peer, rp];
        links.extend([b"c", b"d"].map(|id| p.leech.runner.add_peer(id, p.now)));
        p.leech.runner.run_swarm(rp, rs, 2, 1, p.now).unwrap();
        leaf.runner.run_swarm(lp, ls, 1, 2, p.now).unwrap();
        // Of a queue on its links from two seconds on, and gone again.
        let ms = Duration::from_millis;
        let (mut infos, mut stats) = (Vec::new(), Vec::new());
        let mut reports = Vec::new();
        for k in 0..60 {
            // It takes its children by a capacity it knows, and from a second
            // on goes by what it reads.
            let known = (k < 10).then_some(10_000_000);
            p.leech.runner.set_upload_capacity(known);
            if k == 2 {
                for s in 0..2 {
                    let start = Bin(2 * u64::from(s));
                    leaf.runner
                        .legacy_mut()
                        .unwrap()
                        .request_stream(lp, ls, s, start)
                        .unwrap();
                }
            }
            for &peer in &links {
                let excess = ms(if (20..40).contains(&k) { 80 } else { 1 });
                let path = PathReading {
                    at: p.now,
                    recent_min: Some(ms(30) + excess),
                    rtt: ms(30) + excess,
                    queued: Some(crate::upload_meter::APP_LIMITED_QUEUED),
                    ..link(150_000, 30, 30, 30)
                };
                p.leech.runner.set_peer_path(peer, Some(path));
            }
            relayed_one(&mut p, &mut leaf, rp);
            infos.push(p.leech.runner.upload.info(p.now));
            stats.push(p.leech.runner.legacy().unwrap().push_stats(rs).unwrap());
            reports.extend(p.leech.runner.take_push_reads());
        }
        let (made, uses) = p.leech.runner.upload.uses();
        assert!(made == (1, 0) && uses > 60, "{made:?} {uses}");
        ((infos, stats, p.frames), reports)
    };
    let (main, reports) = run(UploadMeterKind::Main);
    let last = main.1.last().unwrap();
    assert!(last.children >= 1 && last.upload_capacity > 0, "{last:?}");
    assert!(reports.len() > 5, "{reports:?}");
    // Its readings were of every kind: rising, and from a queue on by what it
    // delivered.
    let drained = |u: &UploadInfo| match u.reading {
        CapacityReading::Busy(b) => b.drained.is_some(),
        CapacityReading::Uplink(_) | CapacityReading::Carried(_) => panic!("{u:?}"),
    };
    let first = main.0.iter().position(drained).unwrap();
    assert!((18..40).contains(&first), "{first}");
    assert!(main.0[first..].iter().all(drained));
    assert_eq!(run(UploadMeterKind::Uplink), (main, reports));
}

/// A clock that steps back holds the runner's tick, and with it the meter's
/// reading, until it is past where it was. What the frames take meanwhile
/// counts then, and the reports of it.
#[test]
fn a_step_back_of_the_clock_holds_the_uplink_meters_reading() {
    let mut p = metered_pair(UploadMeterKind::Uplink);
    pushed_munros(&mut p);
    let reading = driven(&mut p).unwrap();
    let (from, taken) = (p.frames.len(), metered_inputs(&mut p).taken_10s);
    p.now -= Duration::from_secs(2);
    for _ in 0..4 {
        pushed_one(&mut p);
        assert_eq!(last_reading(&mut p), Some(reading));
        assert_eq!(driven(&mut p), Some(reading));
    }
    assert!(seeds_bytes(&p, from) > 2.0 * MUNRO as f64);
    p.now += Duration::from_secs(2);
    p.tick(100);
    let i = metered_inputs(&mut p);
    assert_eq!(i.taken_10s, taken + seeds_bytes(&p, from));
    pushed_munros(&mut p);
    let i = metered_inputs(&mut p);
    let units = i.links[0].units.iter().filter(|u| u.bytes > 0.0);
    assert!(units.count() > 3, "{i:?}");
    assert_ne!(last_reading(&mut p), Some(reading));
    assert_eq!(driven(&mut p), last_reading(&mut p));
}

#[test]
fn the_uplink_meter_follows_the_peers() {
    let mut p = metered_pair(UploadMeterKind::Uplink);
    pushed_munros(&mut p);
    let before = metered_inputs(&mut p);
    let gone = p.seed.peer;
    p.seed.runner.set_peer_unsent(gone, Some(9_000), p.now);
    p.seed.runner.remove_peer(gone);
    // Its units and its level go, its bytes stay the node's; what still
    // comes of it is nothing's.
    p.seed.runner.set_peer_unsent(gone, Some(9_000), p.now);
    let i = metered_inputs(&mut p);
    assert_eq!((i.present, i.links.len(), i.unsent_newest), (0.0, 0, 0.0));
    assert_eq!(i.taken_10s, before.taken_10s);
    let back = p.seed.runner.add_peer(b"leech", p.now);
    assert_ne!(back, gone);
    let i = metered_inputs(&mut p);
    assert_eq!((i.present, i.links[0].push_1s), (1.0, 0.0));
    // A driver that can't tell its level says nothing.
    p.seed.runner.set_peer_unsent(back, None, p.now);
    p.seed.runner.handle_timeout(p.now + TICK_INTERVAL);
    assert!(last_reading(&mut p).is_some());
    assert_eq!(driven(&mut p), None);
}

// --- the meter log -----------------------------------------------------------

/// A metered pair's run with the meter log on or off: the pair, and the two
/// ends' records, drained as they come. The seed's links are read and measured,
/// a peer comes, holds data back and goes, a second hybrid swarm takes the
/// uplink meter's role away and gives it back, and a driver that read the links
/// or didn't turns to the other. The kind is set after the log is turned on, or
/// before (`kind_first`), as a node's driver sets it.
fn logged_run(
    kind: UploadMeterKind,
    kind_first: bool,
    reads_unsent: bool,
    log: bool,
) -> (Pair, [Vec<MeterRecord>; 2]) {
    let mut p = metered_pair_set(kind, reads_unsent, |r| {
        if kind_first {
            r.set_upload_meter(kind);
        }
        r.set_meter_log(log);
    });
    let mut logs: [Vec<MeterRecord>; 2] = Default::default();
    let drain = |p: &mut Pair, logs: &mut [Vec<MeterRecord>; 2]| {
        let [seed, leech] = logs;
        assert_eq!(p.seed.runner.drain_meter_log(|r| seed.push(r)), 0);
        assert_eq!(p.leech.runner.drain_meter_log(|r| leech.push(r)), 0);
    };
    let mut second = None;
    let mut reads = reads_unsent;
    let (mut idle, mut gone) = (None, None);
    for i in 0..400u32 {
        pushed_one(&mut p);
        let now = p.now;
        let r = &mut p.seed.runner;
        let peer = p.seed.peer;
        // As a driver does: while it is asked.
        if r.wants_unsent() && (reads || i % 50 < 40) {
            r.set_peer_unsent(peer, Some(u64::from(i % 7 == 0) * 3_000), now);
            if let Some(idle) = idle {
                r.set_peer_unsent(idle, Some(200_000), now);
            }
        }
        r.set_peer_path(peer, Some(link(200_000 + u64::from(i), 20, 30, 25)));
        r.note_link_written(peer, 100 + u64::from(i), now);
        // A driver late to hear that a peer went.
        if let Some(gone) = gone {
            r.set_peer_unsent(gone, Some(1_000), now);
            r.note_link_written(gone, 10, now);
            r.set_peer_link(gone, MeterLinkKind::Tcp, now);
        }
        match i {
            60 => {
                let added = r.add_peer(b"idle", now);
                r.set_peer_link(added, MeterLinkKind::DataChannel, now);
                idle = Some(added);
            }
            90 => r.set_upload_capacity(Some(5_000_000)),
            120 => {
                gone = idle.take();
                r.remove_peer(gone.unwrap());
            }
            250 => second = Some(Does::Relays.add(r, 9)),
            280 => {
                r.remove_swarm(second.unwrap());
            }
            320 => {
                reads = !reads;
                r.set_reads_unsent(reads);
            }
            _ => {}
        }
        drain(&mut p, &mut logs);
    }
    (p, logs)
}

/// An input a meter took, and its time.
type Took = (Time, MeterInput);

/// Where two meters' inputs first part, if they do: its index, and the input
/// each took there.
fn parted<'a>(a: &'a [Took], b: &'a [Took]) -> Option<(usize, Option<&'a Took>, Option<&'a Took>)> {
    let n = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    (n < a.len().max(b.len())).then(|| (n, a.get(n), b.get(n)))
}

fn ticks(log: &[MeterRecord]) -> impl Iterator<Item = &MeterTick> {
    log.iter().filter_map(|r| match &r.input {
        MeterInput::Tick(t) => Some(&**t),
        _ => None,
    })
}

/// The meter log changes no frame and no pick, and a replay of it reads what the
/// node read, to the bit, at the seed and at its viewer, of every kind of meter
/// and of a driver that reads the links or doesn't. A reading's values make it
/// again, and the records' times don't step back. The carried meter's readings
/// are those of a candidate handed the log's records, as a replay by name
/// hands them, at every tick, and the replay's carried meter takes what the
/// node's took since the log began, whether that was there before the log or
/// came after.
#[test]
fn a_meter_log_replays_what_the_node_read() {
    use UploadMeterKind::{Carried, Main, Uplink};
    for (kind, kind_first) in [
        (Main, false),
        (Uplink, false),
        (Carried, false),
        (Carried, true),
    ] {
        for reads_unsent in [true, false] {
            let case = format!("{kind:?} {kind_first} {reads_unsent}");
            let (mut off, none) = logged_run(kind, kind_first, reads_unsent, false);
            let (mut on, logs) = logged_run(kind, kind_first, reads_unsent, true);
            assert!(none.iter().all(Vec::is_empty), "{case}");
            assert_eq!(off.frames, on.frames, "{case}");
            assert_eq!(
                off.seed.runner.upload.uses().0,
                on.seed.runner.upload.uses().0,
                "{case}"
            );
            // The carried meter takes the same inputs and reads the same, log
            // or not, but the hint a log restates as it begins, to one that was
            // there before.
            if kind == Carried {
                let now = on.now;
                for (a, b) in [
                    (&mut off.seed, &mut on.seed),
                    (&mut off.leech, &mut on.leech),
                ] {
                    let (a, b) = (&mut a.runner.upload, &mut b.runner.upload);
                    let (off_took, on_took) = (a.carried_taken(), b.carried_taken());
                    let (off_took, on_took) = (off_took.unwrap(), on_took.unwrap());
                    let restated = usize::from(kind_first);
                    assert_eq!(parted(off_took, &on_took[restated..]), None, "{case}");
                    if kind_first {
                        assert_eq!(on_took[0].1, MeterInput::Hint(None), "{case}");
                    }
                    assert_eq!(a.info(now).reading, b.info(now).reading, "{case}");
                }
            }
            // Nothing of a link once its peer is gone.
            for log in &logs {
                let mut gone = std::collections::BTreeSet::new();
                for r in log {
                    match r.input {
                        MeterInput::PeerRemoved { peer, .. } => {
                            gone.insert(peer);
                        }
                        MeterInput::PeerAdded(peer) => {
                            gone.remove(&peer);
                        }
                        MeterInput::Unsent { peer, .. }
                        | MeterInput::LinkWritten { peer, .. }
                        | MeterInput::Link { peer, .. }
                        | MeterInput::Received { peer, .. } => {
                            assert!(!gone.contains(&peer), "{case}: {r:?}");
                        }
                        _ => {}
                    }
                }
            }
            for (end, log) in logs.iter().enumerate() {
                let mut replay = MeterReplay::live();
                let mut candidate = registry::candidate(CARRIED).unwrap();
                let mut by_name = None;
                let (mut read, mut uplink, mut carried) = (0, 0, 0);
                let mut at = Time::NIL;
                for (i, r) in log.iter().enumerate() {
                    assert!(at.is_nil() || r.at >= at, "{case} {end} {i}: {r:?}");
                    at = r.at;
                    let answer = replay.apply(r);
                    if let Some(input) = Delivered::new(r.input.clone()) {
                        candidate.input(r.at, &input);
                        if matches!(r.input, MeterInput::Tick(_)) {
                            by_name = candidate.reading(r.at);
                        }
                    }
                    if let Some(was) = r.read {
                        let answer = answer.unwrap();
                        assert!(answer.same_bits(&was), "{case} {end} {i}");
                        let again = MeterReading::from_parts(was.parts());
                        assert_eq!(again, was, "{case} {end} {i}");
                        read += 1;
                        uplink += usize::from(was.by_uplink() && was.capacity().is_some());
                        assert_eq!(was.by_carried(), kind == Carried, "{case} {end} {i}");
                        if let CapacityParts::Carried { capacity, .. } = was.parts().capacity {
                            let bits = |x: Option<f64>| x.map(f64::to_bits);
                            assert_eq!(bits(capacity), bits(by_name), "{case} {end} {i}");
                            carried += usize::from(capacity.is_some());
                        }
                    }
                }
                assert!(read > 300, "{case} {end}: {read}");
                let seeds_by_uplink = end == 0 && kind == Uplink;
                assert_eq!(uplink > 0, seeds_by_uplink, "{case} {end}: {uplink}");
                // The carried meter reads at the seed and at its viewer, and
                // the replay's, made at the log's pick, took what the node's
                // took, at the same times.
                assert_eq!(carried > 300, kind == Carried, "{case} {end}: {carried}");
                let live = [&on.seed, &on.leech][end].runner.upload.carried_taken();
                let replayed = replay.carried_taken();
                assert_eq!(replayed.is_some(), kind == Carried, "{case} {end}");
                assert_eq!(live.is_some(), kind == Carried, "{case} {end}");
                let (live, replayed) = (live.unwrap_or_default(), replayed.unwrap_or_default());
                assert_eq!(parted(live, replayed), None, "{case} {end}");
            }
            let has =
                |end: usize, f: fn(&MeterInput) -> bool| logs[end].iter().any(|r| f(&r.input));
            assert!(has(
                0,
                |x| matches!(x, MeterInput::Tick(t) if !t.reports.is_empty())
            ));
            assert!(has(0, |x| matches!(x, MeterInput::Unsent { .. })));
            assert!(has(0, |x| matches!(x, MeterInput::PeerRemoved { .. })));
            assert!(has(0, |x| matches!(
                x,
                MeterInput::Link {
                    kind: MeterLinkKind::DataChannel,
                    ..
                }
            )));
            // What the transport was said to take, whole.
            let written: u64 = logs[0]
                .iter()
                .filter_map(|r| match r.input {
                    MeterInput::LinkWritten { bytes, .. } => Some(bytes),
                    _ => None,
                })
                .sum();
            assert_eq!(written, (0..400).map(|i| 100 + i).sum::<u64>(), "{case}");
            assert!(has(1, |x| matches!(x, MeterInput::Received { .. })));
            let turned: std::collections::BTreeSet<bool> =
                ticks(&logs[0]).map(|t| t.reads_unsent).collect();
            assert_eq!(turned.len(), 2, "{case}");
            assert_facts(&case, &p_keys(&on), &logs);
        }
    }
}

/// The two ends' keys: the seed's swarm and its viewer, and the viewer's.
fn p_keys(p: &Pair) -> [(SwarmKey, PeerKey); 2] {
    [(p.seed.swarm, p.seed.peer), (p.leech.swarm, p.leech.peer)]
}

/// What the records of a [`logged_run`] say of its two ends.
fn assert_facts(case: &str, keys: &[(SwarmKey, PeerKey); 2], logs: &[Vec<MeterRecord>; 2]) {
    let [(swarm, viewer), (leech_swarm, parent)] = *keys;
    // Who takes streams from whom.
    let channel = |end: usize, swarm, peer| {
        ticks(&logs[end])
            .flat_map(|t| &t.channels)
            .filter(|c| c.swarm == swarm && c.peer == peer)
            .map(|c| (c.takes, c.gives))
            .max()
            .unwrap()
    };
    assert_eq!(channel(0, swarm, viewer), (2, 0), "{case}");
    assert_eq!(channel(1, leech_swarm, parent), (0, 2), "{case}");
    // The seed's budget and the push its subscriptions commit.
    let (mut budgets, mut committed) = (0, 0);
    for t in ticks(&logs[0]) {
        for s in t.swarms.iter().filter(|s| s.swarm == swarm) {
            // Each at a stream's rate, a munro of its two every 100 ms with
            // the push overhead, once the munros of the window are stored:
            // 16, the last 1.5 s after the first.
            let children: usize = s.children.iter().sum();
            let cost = MUNRO as f64
                * 10.0
                * crate::swarm_controller::legacy::scheduler_peer::push::PUSH_OVERHEAD
                / 2.0;
            let want = if s.elapsed > Duration::from_millis(1500) {
                children as f64 * cost
            } else {
                0.0
            };
            assert!(
                (s.committed - want).abs() <= want * 1e-9,
                "{case}: {} {want} at {:?}",
                s.committed,
                s.elapsed
            );
            committed += usize::from(s.committed > 0.0);
            if let Some(b) = s.budget {
                assert!(b.window >= 1 && b.paid >= 1, "{case}: {b:?}");
                budgets += 1;
            }
        }
    }
    assert!(
        budgets > 100 && committed > 100,
        "{case}: {budgets} {committed}"
    );
    // What the viewer was pushed, chunk by chunk.
    let pushed: Vec<u32> = logs[1]
        .iter()
        .filter_map(|r| match r.input {
            MeterInput::Pushed {
                peer,
                swarm,
                bytes,
                parent: true,
                ..
            } => {
                assert_eq!((peer, swarm), (parent, leech_swarm), "{case}");
                Some(bytes)
            }
            _ => None,
        })
        .collect();
    assert!(pushed.len() > 1_000, "{case}: {}", pushed.len());
    assert!(pushed.iter().all(|&b| b <= 1024), "{case}");
    let total: u64 = pushed.iter().map(|&b| u64::from(b)).sum();
    assert!(total > 1000 * pushed.len() as u64, "{case}: {total}");
    // The seed's frames: data of a swarm, control of several, each peer's.
    let (mut pushes, mut control, mut of_swarms, mut wrote) = (0, 0, 0, 0);
    for r in &logs[0] {
        match r.input {
            MeterInput::Taken {
                class: Class::Push,
                swarm,
                unit,
                bytes,
                ..
            } => {
                assert!(swarm.is_some() && unit.is_some(), "{case}");
                pushes += bytes;
            }
            MeterInput::Taken {
                class: Class::Control,
                swarm,
                unit,
                bytes,
                ..
            } => {
                assert!(swarm.is_none() && unit.is_none(), "{case}");
                control += bytes;
            }
            MeterInput::Control { bytes, .. } => of_swarms += bytes,
            MeterInput::Wrote { peer, bytes } => {
                assert!(bytes > 0, "{case}: a frame of nothing");
                assert_eq!(peer, viewer, "{case}");
                wrote += bytes;
            }
            _ => {}
        }
    }
    assert!(pushes > 0 && of_swarms > 0, "{case}: {pushes} {of_swarms}");
    assert!(of_swarms <= control, "{case}: {of_swarms} {control}");
    // A frame's header is counted in what took it, not in what was written.
    assert!(wrote > pushes - pushes / 100, "{case}: {wrote} {pushes}");
}

/// A tick's channels say how much each swarm has queued for each peer, in
/// bytes, and of what class.
#[test]
fn a_meter_log_says_what_is_queued() {
    let mut p = metered_pair_set(UploadMeterKind::Main, true, |r| r.set_meter_log(true));
    pushed_munros(&mut p);
    p.seed.runner.drain_meter_log(|_| {});
    p.write(3);
    p.now += Duration::from_millis(100);
    p.seed.runner.handle_timeout(p.now);
    let mut log = vec![];
    p.seed.runner.drain_meter_log(|r| log.push(r));
    let queued: Vec<_> = ticks(&log)
        .flat_map(|t| &t.channels)
        .map(|c| (c.queued_push_bytes, c.queued_answer_bytes))
        .collect();
    assert_eq!(queued, [(3 * MUNRO as u64, 0)]);
}

/// A swarm's queued answers, those that wait for a push, are told apart from
/// its pushes, in bytes.
#[test]
fn a_meter_log_says_what_answers_are_queued() {
    let mut s = Star::new(2);
    s.subscribe_first();
    s.seed.set_meter_log(true);
    // A munro: pushes for leech 0, HAVEs and then requests from leech 1, whose
    // answers wait.
    s.write(1);
    s.down(1);
    assert!(s.up(1) > 0);
    let held = s.down(1);
    assert_eq!(s.data(&held), 0);
    s.seed.drain_meter_log(|_| {});
    s.now += Duration::from_millis(100);
    s.seed.handle_timeout(s.now);
    let mut log = vec![];
    s.seed.drain_meter_log(|r| log.push(r));
    let queued: Vec<_> = ticks(&log)
        .flat_map(|t| &t.channels)
        .map(|c| (c.peer, c.queued_push_bytes, c.queued_answer_bytes))
        .collect();
    // The push is the munro, the answers the half of it asked so far.
    let (munro, asked) = (MUNRO as u64, MUNRO as u64 / 2);
    assert_eq!(queued, [(s.peers[0], munro, 0), (s.peers[1], 0, asked)]);
    // What was queued is what goes.
    s.down(0);
    let answered = s.down(1);
    assert_eq!(s.data(&answered) * 1024, asked);
}

/// What the meter log says a frame took is what the frame holds: each
/// swarm's control bytes, and each data payload with its swarm, the frame's
/// header in the first data's or else in the control's.
#[test]
fn a_meter_log_says_whose_each_frames_bytes_are() {
    let mut p = Pair::built(hybrid(), hybrid(), |r| r.set_meter_log(true));
    let key = strims_crypto::key_from_seed(&[5; 32]);
    let (mut writer, swarm) = Writer::new(
        WriterOptions {
            swarm_options: hybrid(),
            key: key.clone(),
        },
        p.now,
    )
    .unwrap();
    let second = p.seed.runner.add_swarm(swarm);
    let swarm = Swarm::new(SwarmId::new(&key.public), hybrid()).unwrap();
    let ls = p.leech.runner.add_swarm(swarm);
    let (sp, lp, first) = (p.seed.peer, p.leech.peer, p.seed.swarm);
    p.seed.runner.run_swarm(sp, second, 3, 4, p.now).unwrap();
    p.leech.runner.run_swarm(lp, ls, 4, 3, p.now).unwrap();
    // The first swarm is pushed, the second pulled.
    p.seed
        .runner
        .legacy_mut()
        .unwrap()
        .pin_seed_allocation(first, Some(vec![vec![sp]]))
        .unwrap();
    p.seed
        .runner
        .legacy_mut()
        .unwrap()
        .pin_seed_allocation(second, Some(vec![vec![]]))
        .unwrap();
    p.tick(100);
    p.leech
        .runner
        .legacy_mut()
        .unwrap()
        .request_stream(lp, p.leech.swarm, 0, Bin(0))
        .unwrap();
    p.tick(100);
    let cfg = p.seed.runner.swarm(first).unwrap().reader_config();
    let data: Vec<u8> = (0..MUNRO as u64).map(byte).collect();
    let mut buf = vec![0u8; MTU];
    // Of each swarm: control bytes, pushed frames and answers.
    let mut seen: BTreeMap<SwarmKey, (u64, usize, usize)> = BTreeMap::new();
    for _ in 0..20 {
        p.write(1);
        p.seed
            .runner
            .write(second, &mut writer, p.now, &data)
            .unwrap();
        for _ in 0..5 {
            p.now += Duration::from_millis(20);
            p.seed.runner.handle_timeout(p.now);
            p.leech.runner.handle_timeout(p.now);
            loop {
                let mut moved = false;
                while p.seed.runner.wants_transmit(sp) {
                    p.seed.runner.drain_meter_log(|_| {});
                    let n = p.seed.runner.poll_transmit(sp, p.now, &mut buf);
                    if n == 0 {
                        break;
                    }
                    moved = true;
                    let (mut control, mut taken) = (Vec::new(), Vec::new());
                    p.seed.runner.drain_meter_log(|r| match r.input {
                        MeterInput::Control { swarm, bytes, .. } => control.push((swarm, bytes)),
                        MeterInput::Taken {
                            class,
                            swarm,
                            unit,
                            bytes,
                            ..
                        } => {
                            assert_eq!(unit.is_some(), class == Class::Push);
                            taken.push((class, swarm, bytes));
                        }
                        _ => {}
                    });
                    let (mut want_control, mut want_data) = (Vec::new(), Vec::new());
                    let mut header = FRAME_HEADER_LEN;
                    for (h, payload) in FrameReader::new(&buf[..n]).map(Result::unwrap) {
                        let of = match h.channel {
                            2 => first,
                            4 => second,
                            c => panic!("channel {c}"),
                        };
                        let len = (h.byte_len() + payload.len()) as u64;
                        let is_data = Reader::new(cfg, payload)
                            .any(|m| matches!(m.unwrap(), Message::Data(_)));
                        if is_data {
                            want_data.push((Some(of), len + std::mem::take(&mut header)));
                        } else {
                            want_control.push((of, len));
                        }
                    }
                    assert_eq!(control, want_control);
                    let sum: u64 = want_control.iter().map(|&(_, b)| b).sum();
                    if sum > 0 {
                        let last = taken.pop().unwrap();
                        assert_eq!(last, (Class::Control, None, sum + header));
                    }
                    let got: Vec<_> = taken.iter().map(|&(_, s, b)| (s, b)).collect();
                    assert_eq!(got, want_data);
                    for (swarm, bytes) in control {
                        seen.entry(swarm).or_default().0 += bytes;
                    }
                    for (class, swarm, _) in taken {
                        let of = seen.entry(swarm.unwrap()).or_default();
                        match class {
                            Class::Push => of.1 += 1,
                            Class::Answer => of.2 += 1,
                            _ => panic!("{class:?} among the data"),
                        }
                    }
                    p.leech
                        .runner
                        .handle_frame(lp, p.now, FrameRead::default(), &buf[..n])
                        .unwrap();
                }
                while p.leech.runner.wants_transmit(lp) {
                    let n = p.leech.runner.poll_transmit(lp, p.now, &mut buf);
                    if n == 0 {
                        break;
                    }
                    moved = true;
                    p.seed
                        .runner
                        .handle_frame(sp, p.now, FrameRead::default(), &buf[..n])
                        .unwrap();
                }
                if !moved {
                    break;
                }
            }
        }
    }
    let (one, two) = (seen[&first], seen[&second]);
    assert!(one.0 > 0 && one.1 > 100, "{one:?}");
    assert!(two.0 > 0 && two.1 == 0 && two.2 > 100, "{two:?}");
}

/// Levels that only the meter log asks for are no word of a link: a node whose
/// driver doesn't read them all has the uplink meter no sooner with the log on.
#[test]
fn levels_read_for_the_meter_log_alone_pick_no_meter() {
    for log in [false, true] {
        let mut p = metered_pair_set(UploadMeterKind::Main, false, |r| r.set_meter_log(log));
        pushed_one(&mut p);
        let (peer, now) = (p.seed.peer, p.now);
        let r = &mut p.seed.runner;
        assert_eq!(r.wants_unsent(), log);
        assert!(!r.meter_wants_unsent());
        // As a driver does: while it is asked.
        if r.wants_unsent() {
            r.set_peer_unsent(peer, Some(0), now);
        }
        r.set_upload_meter(UploadMeterKind::Uplink);
        assert!(!r.runs_uplink_meter(), "{log}");
        // A level the meter asks for is.
        assert!(r.meter_wants_unsent(), "{log}");
        r.set_peer_unsent(peer, Some(0), now);
        pushed_one(&mut p);
        assert!(p.seed.runner.runs_uplink_meter(), "{log}");
    }
}

/// A log turned on after the runner's first peer or swarm, or not drained
/// within its cap, counts what it lacks.
#[test]
fn a_meter_log_counts_what_it_lacks() {
    let mut r = Runner::new(det_rng(1));
    r.set_meter_log(true);
    let peer = r.add_peer(b"a", t(0));
    assert_eq!(r.drain_meter_log(|_| {}), 0);
    for _ in 0..METER_LOG_CAP + 3 {
        r.set_peer_unsent(peer, Some(0), t(0));
    }
    let mut kept = 0;
    assert_eq!(r.drain_meter_log(|_| kept += 1), 3);
    assert_eq!((kept, r.drain_meter_log(|_| {})), (METER_LOG_CAP, 0));

    let mut r = Runner::new(det_rng(1));
    r.add_peer(b"a", t(0));
    r.set_meter_log(true);
    assert_eq!(r.drain_meter_log(|_| {}), 1);
}

/// The margin reaches every swarm's scheduler, one that starts after it is
/// set as one already running, and the uplink meter's share of the budget.
#[test]
fn the_margin_reaches_every_swarms_targets_and_the_meter() {
    let targets = |n: &Node| {
        n.runner
            .legacy()
            .unwrap()
            .scheduler_of(n.swarm)
            .unwrap()
            .s
            .targets
    };
    let alloc = |n: &Node| n.runner.upload.alloc();
    // Set before the channels open: each scheduler starts with it.
    let hi = UtilizationTargets::scaled(1.3);
    let p = Pair::built(hybrid(), hybrid(), |r| r.set_utilization_margin(1.3));
    for n in [&p.seed, &p.leech] {
        assert_eq!((targets(n), alloc(n)), (hi, hi.alloc));
    }
    // Unset, margin 1's; set later, the running scheduler takes it.
    let mut p = Pair::with(hybrid(), hybrid());
    let one = UtilizationTargets::default();
    assert_eq!((targets(&p.seed), alloc(&p.seed)), (one, one.alloc));
    let lo = UtilizationTargets::scaled(0.6);
    p.seed.runner.set_utilization_margin(0.6);
    assert_eq!((targets(&p.seed), alloc(&p.seed)), (lo, lo.alloc));
    assert_eq!(targets(&p.leech), one);
}

/// The controller-generic tests under the reference controller, `pull`
/// ([`crate::swarm_controller::pull`]).
mod pull {
    use super::*;

    fn controller() -> SwarmControllerKind {
        SwarmControllerKind::from_name("pull").unwrap()
    }

    #[test]
    fn transfer_between_runners() {
        transfer(controller());
    }

    #[test]
    fn channel_bytes_add_up_to_the_frames() {
        channel_bytes(controller());
    }

    #[test]
    fn a_swarms_upload_outlives_its_channels() {
        swarm_upload(controller());
    }

    #[test]
    fn pull_measures_no_stream_rate() {
        assert_eq!(stream_rates(controller(), 1), [None; 3]);
    }

    #[test]
    fn writer_reset_restarts_the_stream() {
        writer_reset(controller());
    }

    #[test]
    fn incompatible_handshake_fails_the_frame() {
        incompatible_handshake(controller());
    }

    #[test]
    fn run_swarm_errors() {
        run_swarm_refusals(controller());
    }

    #[test]
    fn unknown_channels_are_skipped() {
        unknown_channels(controller());
    }

    #[test]
    fn events_tell_the_driver_what_to_do() {
        events(controller());
    }

    #[test]
    fn a_rewind_fetches_the_chunks_before_the_tail() {
        rewind_fetches(controller());
    }

    #[test]
    fn an_early_signed_munro_sends_only_what_was_written() {
        early_signed_munro(controller());
    }

    #[test]
    #[ignore = "pull refuses a rewind into units with data-less chunks (Unavailable): it wants every missing chunk announced, data-less ones too"]
    fn a_rewind_into_early_signed_munros_reads_their_dataless_chunks_as_zeros() {
        rewind_into_early_signed_munros(controller());
    }

    #[test]
    fn a_rewind_out_of_reach_is_refused_and_reading_goes_on() {
        rewind_out_of_reach(controller());
    }

    #[test]
    fn readers_share_a_backlog_and_a_cancel_stops_it() {
        shared_backlog(controller());
    }

    #[test]
    fn a_backlog_ends_with_the_last_channel() {
        backlog_ends_with_the_last_channel(controller());
    }
}

/// The controller-generic tests under the closed-loop controller, `flow`
/// ([`crate::swarm_controller::flow`]).
mod flow {
    use super::*;

    fn controller() -> SwarmControllerKind {
        SwarmControllerKind::from_name("flow").unwrap()
    }

    #[test]
    fn transfer_between_runners() {
        transfer(controller());
    }

    #[test]
    fn channel_bytes_add_up_to_the_frames() {
        channel_bytes(controller());
    }

    #[test]
    fn a_swarms_upload_outlives_its_channels() {
        swarm_upload(controller());
    }

    #[test]
    fn the_stream_rate_is_the_sources() {
        stream_rate(controller());
    }

    #[test]
    fn writer_reset_restarts_the_stream() {
        writer_reset(controller());
    }

    #[test]
    fn incompatible_handshake_fails_the_frame() {
        incompatible_handshake(controller());
    }

    #[test]
    fn run_swarm_errors() {
        run_swarm_refusals(controller());
    }

    #[test]
    fn unknown_channels_are_skipped() {
        unknown_channels(controller());
    }

    #[test]
    fn events_tell_the_driver_what_to_do() {
        events(controller());
    }

    #[test]
    fn a_rewind_fetches_the_chunks_before_the_tail() {
        rewind_fetches(controller());
    }

    #[test]
    fn an_early_signed_munro_sends_only_what_was_written() {
        early_signed_munro(controller());
    }

    #[test]
    fn a_rewind_into_early_signed_munros_reads_their_dataless_chunks_as_zeros() {
        rewind_into_early_signed_munros(controller());
    }

    #[test]
    fn a_rewind_out_of_reach_is_refused_and_reading_goes_on() {
        rewind_out_of_reach(controller());
    }

    #[test]
    fn readers_share_a_backlog_and_a_cancel_stops_it() {
        shared_backlog(controller());
    }

    #[test]
    fn a_backlog_ends_with_the_last_channel() {
        backlog_ends_with_the_last_channel(controller());
    }
}
