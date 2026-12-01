// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Runner tests: two runners wired back to back with instant delivery.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use crate::answer_gate::BLOCKED_SPAN;
use crate::codec::{ChannelWriter, Have, MessageWriter, Ping, PushRead, PushReadUnit};
use crate::push_read::ReadUnit;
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
    /// A frame's first byte comes this long before the read that completes
    /// it.
    split: Duration,
}

impl Pair {
    fn new(leech_options: SwarmOptions) -> Pair {
        Pair::with(options(), leech_options)
    }

    fn with(seed_options: SwarmOptions, leech_options: SwarmOptions) -> Pair {
        let key = strims_crypto::key_from_seed(&[4; 32]);
        let (writer, swarm) = Writer::new(
            WriterOptions {
                swarm_options: seed_options,
                key: key.clone(),
            },
            t(0),
        )
        .unwrap();
        let mut seed = Runner::new(det_rng(1));
        let seed_reader = swarm.reader();
        let ss = seed.add_swarm(swarm);
        let sp = seed.add_peer(b"leech", t(0));
        seed.run_swarm(sp, ss, 1, 2, t(0)).unwrap();

        let swarm = Swarm::new(SwarmId::new(&key.public), leech_options).unwrap();
        let reader = swarm.reader();
        let mut leech = Runner::new(det_rng(2));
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

#[test]
fn transfer_between_runners() {
    let mut p = Pair::new(options());
    p.tick(100);
    assert!(
        p.leech
            .runner
            .channel_stats(p.leech.peer, p.leech.swarm)
            .unwrap()
            .scheduler
            .handshake_received
    );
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
fn channel_bytes_add_up_to_the_frames() {
    let mut p = Pair::new(options());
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
fn writer_reset_restarts_the_stream() {
    // After a writer reset the stream restarts at bin 0 under a new epoch.
    // The leech must forget the seed's old newest HAVE, or it would ask for
    // nothing until the new stream passed the old position.
    let mut p = Pair::new(options());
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
fn incompatible_handshake_fails_the_frame() {
    let mut p = Pair::new(SwarmOptions {
        chunk_size: 512,
        ..options()
    });
    p.now = t(100);
    p.seed.runner.handle_timeout(p.now);
    let e = p.pump().unwrap_err();
    assert_eq!(
        e,
        RunnerError::Handshake(HandshakeError::IncompatibleChunkSize)
    );
}

#[test]
fn run_swarm_errors() {
    let mut p = Pair::new(options());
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
fn scheduler_lives_with_its_channels() {
    let mut p = Pair::new(options());
    p.tick(100);
    assert!(p.leech.runner.swarm_stats(p.leech.swarm).is_some());
    p.leech.runner.stop_swarm(p.leech.peer, p.leech.swarm);
    assert!(p.leech.runner.swarm_stats(p.leech.swarm).is_none());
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
    assert!(p.leech.runner.peer_stats(p.leech.peer).is_none());
}

/// Subscribes a hybrid leech to the seed's stream (the seed's allocation
/// pinned to it) and pushes it `munros`.
fn push_to_leech(p: &mut Pair, munros: usize) {
    p.seed
        .runner
        .pin_seed_allocation(p.seed.swarm, Some(vec![vec![p.seed.peer]]))
        .unwrap();
    p.tick(100);
    p.leech
        .runner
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
    p.leech.runner.set_forecasts(true);
    push_to_leech(&mut p, 4);
    p
}

#[test]
fn the_forecast_log_outlives_its_scheduler_and_swarm() {
    let take = |n: &mut Node| {
        (
            n.runner.take_forecasts(n.swarm),
            n.runner.take_held(n.swarm),
        )
    };
    let mut p = forecast_transfer();
    let want = take(&mut p.leech);
    assert!(!want.0.0.is_empty() && !want.1.is_empty());
    assert_eq!(take(&mut p.leech), Default::default());

    // The scheduler goes with the last channel.
    let mut p = forecast_transfer();
    p.leech.runner.stop_swarm(p.leech.peer, p.leech.swarm);
    assert!(p.leech.runner.swarm_stats(p.leech.swarm).is_none());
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
    assert!(p.leech.runner.removed_logs.is_empty());
}

/// The seed's seed log, with the request log on, outlives its scheduler and
/// its swarm as the other decision logs do; the leech, no seed, keeps none.
#[test]
fn the_seed_log_outlives_its_scheduler_and_swarm() {
    use crate::{SeedClose, SeedDecisionKind, SendFate, SendHow};
    let run = || {
        let mut p = Pair::with(hybrid(), hybrid());
        p.seed.runner.set_request_log(true);
        p.leech.runner.set_request_log(true);
        push_to_leech(&mut p, 2);
        p
    };
    let take = |n: &mut Node| n.runner.take_seed_log(n.swarm);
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
    assert!(p.seed.runner.swarm_stats(p.seed.swarm).is_none());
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
    r.take_held(s);
    r.take_held_lost(s);
    r.take_haves(s);
    r.take_requests(s);
    assert!(r.removed_logs.is_empty());
}

#[test]
fn the_held_log_has_every_chunk_a_seed_writes_with_or_without_a_channel() {
    let mut p = Pair::with(hybrid(), hybrid());
    p.seed.runner.set_forecasts(true);
    push_to_leech(&mut p, 2);
    let pushed = p.seed.runner.take_held(p.seed.swarm);
    let chunks = pushed.len();
    assert!(chunks > 0 && chunks.is_multiple_of(2), "{pushed:?}");
    // The scheduler goes with the last channel; the runner logs the
    // seed's writes in its place, each at its write.
    p.seed.runner.stop_swarm(p.seed.peer, p.seed.swarm);
    assert!(p.seed.runner.swarm_stats(p.seed.swarm).is_none());
    p.tick(50);
    p.write(2);
    let alone = p.seed.runner.take_held(p.seed.swarm);
    let next: Vec<Bin> = (0..chunks as u64)
        .map(|i| Bin(2 * (chunks as u64 + i)))
        .collect();
    assert_eq!(alone.iter().map(|h| h.bin).collect::<Vec<_>>(), next);
    assert!(alone.iter().all(|h| h.at == p.now), "{alone:?}");
    assert!(p.seed.runner.take_held(p.seed.swarm).is_empty());
}

#[test]
fn the_parent_log_outlives_its_scheduler_and_swarm() {
    let mut p = Pair::with(hybrid(), hybrid());
    p.leech.runner.set_parent_log(true);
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
    assert_eq!(p.leech.runner.take_parent_changes(), (vec![open], 0));
    assert_eq!(p.leech.runner.take_parent_changes(), Default::default());

    // The scheduler goes with the last channel, and the swarm with it.
    p.leech.runner.stop_swarm(peer, swarm);
    assert!(p.leech.runner.swarm_stats(swarm).is_none());
    assert!(p.leech.runner.remove_swarm(swarm).is_some());
    assert_eq!(p.leech.runner.take_parent_changes(), (vec![lost], 0));

    // Off, it keeps nothing.
    let mut p = Pair::with(hybrid(), hybrid());
    push_to_leech(&mut p, 2);
    assert_eq!(p.leech.runner.take_parent_changes(), Default::default());
}

#[test]
fn unknown_channels_are_skipped() {
    let mut p = Pair::new(options());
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

#[test]
fn events_tell_the_driver_what_to_do() {
    let mut p = Pair::new(options());
    // The new channel queued its handshake for the next tick.
    assert!(!p.seed.runner.wants_transmit(p.seed.peer));
    assert_eq!(p.seed.runner.poll_timeout(), Some(t(0) + TICK_INTERVAL));
    p.seed.runner.handle_timeout(t(0) + TICK_INTERVAL);
    let events: Vec<_> = core::iter::from_fn(|| p.seed.runner.poll_event()).collect();
    assert!(events.contains(&Event::Transmit(p.seed.peer)), "{events:?}");
    assert!(p.seed.runner.wants_transmit(p.seed.peer));
    let mut buf = vec![0u8; MTU];
    let n = p.seed.runner.poll_transmit(p.seed.peer, t(100), &mut buf);
    assert!(n > 0);
    assert!(!p.seed.runner.wants_transmit(p.seed.peer));

    // The leech answers a frame right away (a pong is due).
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
            r.peers[peers[i]].useful.add(rate / 10, t(ms));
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
        p.leech.runner.request_stream(peer, swarm, 0, Bin(0)),
        Err(RunnerError::HandshakePending)
    );
    p.tick(100);
    assert_eq!(
        p.leech.runner.request_stream(peer, swarm, 0, Bin(0)),
        Ok(())
    );
}

#[test]
fn stream_subscription_pushes_data() {
    // STREAM_REQUEST -> STREAM_OPEN -> pushes, through
    // `Runner::request_stream`.
    let mut p = Pair::new(options());
    p.tick(100);
    p.write(2);
    for _ in 0..10 {
        p.tick(50);
    }
    p.leech
        .runner
        .request_stream(p.leech.peer, p.leech.swarm, 0, Bin(0))
        .unwrap();
    p.tick(100);
    assert_eq!(
        p.seed.runner.swarm_stats(p.seed.swarm).unwrap().subscribers,
        1
    );
    assert_eq!(
        p.leech
            .runner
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
        .cancel_stream(p.leech.peer, p.leech.swarm, 0)
        .unwrap();
    p.tick(100);
    assert_eq!(
        p.seed.runner.swarm_stats(p.seed.swarm).unwrap().subscribers,
        0
    );
    assert_eq!(
        p.leech
            .runner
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
        if p.seed.runner.peer_stats(p.seed.peer).unwrap().queued_data[1] > 0 {
            break;
        }
    }
    assert!(p.seed.runner.peer_stats(p.seed.peer).unwrap().queued_data[1] > 0);
    let mut small = [0u8; 300];
    let mut polls = 0;
    while p.seed.runner.wants_transmit(p.seed.peer) {
        p.seed.runner.poll_transmit(p.seed.peer, p.now, &mut small);
        polls += 1;
        assert!(polls < 1000, "spinning");
    }
    assert_eq!(
        p.seed.runner.peer_stats(p.seed.peer).unwrap().queued_data,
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
    let queued = |p: &Pair| p.seed.runner.peer_stats(p.seed.peer).unwrap().queued_data[1];
    let dropped = |p: &Pair| {
        p.seed
            .runner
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
    assert_eq!(p.seed.runner.peer_stats(p.seed.peer).unwrap().dropped, 0);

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

/// A hybrid transfer: pulled at first, pushed once the leech subscribes
/// (the seed's allocation is pinned to it). Returns the pair and the tap
/// events of the seed and the leech.
fn tapped_transfer(tap: bool) -> (Pair, Vec<TapEvent>, Vec<TapEvent>) {
    let mut p = Pair::with(hybrid(), hybrid());
    p.seed
        .runner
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
    let weight = |p: &Pair| p.seed.runner.peer_qos_weight(p.seed.peer);
    assert_eq!(weight(&p), Some(MIN_PEER_QOS_WEIGHT));
    while p.seed.runner.poll_event().is_some() {}

    p.leech
        .runner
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

    // The leech's cancel goes out at its next tick; the seed only reads it.
    p.leech
        .runner
        .cancel_stream(p.leech.peer, p.leech.swarm, 0)
        .unwrap();
    p.now += Duration::from_millis(100);
    p.leech.runner.handle_timeout(p.now);
    p.pump().unwrap();
    assert_eq!(weight(&p), Some(MIN_PEER_QOS_WEIGHT));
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
    let stats = p.seed.runner.swarm_stats(p.seed.swarm).unwrap();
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
        let a = r.seed_allocation(s, t(10)).unwrap();
        let n = a.neighbours.iter().find(|n| n.peer == peer).unwrap();
        assert_eq!(n.min_rtt, Some(Duration::from_millis(30)));
        let c = r.channel_stats(peer, s).unwrap().scheduler;
        assert_eq!(c.rtt_mean, Duration::ZERO);
    }
}

#[test]
fn the_meter_takes_the_links_excesses() {
    let mut peers: SlotMap<PeerKey, RunnerPeer> = SlotMap::with_key();
    for ms in [10, 40, 90] {
        let mut p = RunnerPeer::new(b"p", t(0));
        p.link_path = Some(PathReading {
            samples: 5,
            at: t(1000),
            rtt: Duration::from_millis(50 + ms),
            base: Some(Duration::from_millis(50)),
            recent_min: Some(Duration::from_millis(50 + ms)),
            in_flight: 0,
            rate: None,
            queued: None,
            written_since: 0,
        });
        peers.insert(p);
    }
    let mut m = UploadMeter::new();
    m.update_queue_delay(&peers, t(1000));
    // The second least of three.
    assert_eq!(m.queue_delay, Some(Duration::from_millis(40)));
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
        r.peers[peers[i]]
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
            .pin_seed_allocation(self.swarm, Some(vec![vec![self.peers[0]]]))
            .unwrap();
        self.tick(100);
        self.tick(100);
        let l = &mut self.leeches[0];
        l.runner.request_stream(l.peer, l.swarm, 0, Bin(0)).unwrap();
        self.pump();
        self.write(1);
        for _ in 0..5 {
            self.tick(100);
        }
        assert!(
            self.seed.swarm_stats(self.swarm).unwrap().pushed_chunks > 0,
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
    assert_eq!(s.seed.held.len(), 1);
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

#[test]
fn a_queue_not_of_the_nodes_own_never_lowers_the_drained_reading() {
    // The node's own data waited: the delivered rate is the uplink's.
    assert!(takes_drained(Some(500_000.0), 300_000.0, true, 0));
    assert!(takes_drained(
        Some(500_000.0),
        300_000.0,
        false,
        APP_LIMITED_QUEUED
    ));
    // A queue it didn't build: only a rate above the reading counts.
    assert!(!takes_drained(Some(500_000.0), 2_000.0, false, 100));
    assert!(!takes_drained(None, 2_000.0, false, 100));
    assert!(takes_drained(Some(500_000.0), 600_000.0, false, 100));
    assert!(!takes_drained(None, 0.0, true, APP_LIMITED_QUEUED));
}

/// A leech that joins `munros` munros into the stream (1 KiB chunks, 64 a
/// munro, a 1024 chunk window) and reads from its first read position.
fn joined_late(o: SwarmOptions, munros: usize) -> Pair {
    let mut p = Pair::with(o.clone(), o);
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

    /// True if the seed heard the leech announce the chunk at `offset`.
    fn seed_heard(&self, offset: u64) -> bool {
        let rs = self.seed.runner.swarms.get(self.seed.swarm).unwrap();
        let c = rs.scheduler.as_ref().unwrap().channels[&self.seed.peer]
            .peer_have_bins
            .clone();
        c.filled_at(Bin(offset / 1024 * 2))
    }
}

/// A leech moves its reader back three munros behind its first read
/// position: the chunks come from the seed, the reader reads exactly the
/// stream from the offset's chunk on, and the leech never announces them.
#[test]
fn a_rewind_fetches_the_chunks_before_the_tail() {
    for o in [options(), hybrid()] {
        let mut p = joined_late(o.clone(), 6);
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
        assert_eq!(p.leech_tail(), at);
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
        for off in (at..tail).step_by(1024) {
            assert!(!p.seed_heard(off), "announced backlog chunk at {off}");
        }
        assert!(p.seed_heard(p.written - 1));
        assert_eq!(p.rewind(at), Ok(Rewind::Done(at)), "within the window");
        if o.push_mode == PushMode::Hybrid {
            let s = p.leech.runner.push_stats(p.leech.swarm).unwrap();
            assert_eq!(s.unsolicited, 0, "backlog answers are answers");
        }
    }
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
#[test]
fn an_early_signed_munro_sends_only_what_was_written() {
    for o in [options(), hybrid()] {
        let mut p = Pair::with(o.clone(), o.clone());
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

/// A leech moves back into munros signed early, to a chunk with data and
/// to a data-less one, which no peer sends or announces: that backlog
/// starts at the chunk's munro, whose chunks of data bring the rest. The
/// reader reads the stream from the chunk on, zeros past each munro's
/// data.
#[test]
fn a_rewind_into_early_signed_munros_reads_their_dataless_chunks_as_zeros() {
    for o in [options(), hybrid()] {
        for dataless in [false, true] {
            let mut p = Pair::with(o.clone(), o.clone());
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

/// A rewind further back than the window reaches, or past the reader's
/// position, is refused, and reading goes on as before.
#[test]
fn a_rewind_out_of_reach_is_refused_and_reading_goes_on() {
    let mut p = joined_late(options(), 20);
    let tail = p.leech_tail();
    let pos = p.leech.reader.position();
    assert_eq!(p.rewind(pos + 1), Err(RewindError::Ahead));
    // a window behind the newest chunk its slot holds a newer one
    assert_eq!(
        p.rewind(tail - 1024 * 1024),
        Err(RewindError::OutsideWindow)
    );
    // inside the ring, below where the seed is asked for anything
    assert_eq!(p.rewind(tail - 1000 * 1024), Err(RewindError::Unavailable));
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

/// Readers share a backlog; one further back extends it; a cancelled
/// backlog stops and a later rewind opens it again.
#[test]
fn readers_share_a_backlog_and_a_cancel_stops_it() {
    let mut p = joined_late(options(), 6);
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
    assert_eq!(backlog(&p), Some((Bin((k - MUNRO as u64) / 1024 * 2), to)));
    for _ in 0..40 {
        p.tick(50);
    }
    let n = &mut p.leech;
    assert_eq!(
        n.runner.rewind(n.swarm, &mut other, k + 4096, p.now),
        Ok(Rewind::Done(k + 4096))
    );
}

/// The last channel closing ends a backlog: nothing fetches it.
#[test]
fn a_backlog_ends_with_the_last_channel() {
    let mut p = joined_late(options(), 6);
    let k = p.leech_tail() - MUNRO as u64;
    assert_eq!(p.rewind(k), Ok(Rewind::Pending));
    p.leech.runner.stop_swarm(p.leech.peer, p.leech.swarm);
    let events: Vec<Event> = core::iter::from_fn(|| p.leech.runner.poll_event()).collect();
    assert!(events.contains(&Event::Readable(p.leech.swarm)));
    assert_eq!(p.rewind(k), Err(RewindError::Unavailable));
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
    let st = p.seed.runner.push_stats(p.seed.swarm).unwrap();
    assert_eq!(st.children, 1);
    assert_eq!((st.pace_channels, st.have_lazy_out), (1, 0));
    let st = p.leech.runner.push_stats(p.leech.swarm).unwrap();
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
        .pin_seed_allocation(p.seed.swarm, Some(pin))
        .unwrap();
    p.tick(100);
    for s in 0..streams {
        let start = Bin(2 * u64::from(s));
        p.leech
            .runner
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
    let queue = |p: &Pair| p.seed.runner.peers[p.seed.peer].push_reads.len();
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
        .pin_seed_allocation(ss, Some(vec![vec![p.seed.peer]; 2]))
        .unwrap();
    p.tick(100);
    for s in 0..2 {
        p.leech
            .runner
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
/// subscribed to both streams.
fn metered_pair(kind: UploadMeterKind) -> Pair {
    let o = || SwarmOptions {
        stream_count: 2,
        ..hybrid()
    };
    let mut p = Pair::with(o(), o());
    for n in [&mut p.seed, &mut p.leech] {
        n.runner.set_push_read(true);
        n.runner.set_upload_meter(kind);
    }
    p.tick(100);
    for s in 0..2 {
        let start = Bin(2 * u64::from(s));
        p.leech
            .runner
            .request_stream(p.leech.peer, p.leech.swarm, s, start)
            .unwrap();
    }
    p.tick(100);
    p
}

/// What a reading of the seed's meter would read of what came by `p.now`.
fn metered_inputs(p: &mut Pair) -> crate::uplink_meter::program::Inputs {
    let load = SeedLoad {
        copies: 1,
        copy_rate: 0.0,
        lowered: false,
        elapsed: Duration::ZERO,
    };
    let m = p.seed.runner.uplink.as_mut().unwrap();
    m.inputs(p.now + Duration::from_millis(10), &load)
}

#[test]
fn the_uplink_meter_runs_while_the_node_allocates_a_swarms_copies() {
    use UploadMeterKind::{Main, Uplink, UplinkShadow};
    for kind in [Main, Uplink, UplinkShadow] {
        let mut p = metered_pair(kind);
        let runs = kind != Main;
        assert_eq!(p.seed.runner.runs_uplink_meter(), runs, "{kind:?}");
        // A viewer's never does.
        assert!(!p.leech.runner.runs_uplink_meter());
        // It runs from the node's first such swarm to its last.
        let pull = SwarmOptions {
            push_mode: PushMode::Off,
            ..options()
        };
        let admits = SwarmOptions {
            seed: crate::SeedPolicy {
                allocation: SeedAllocation::Admission,
                ..Default::default()
            },
            ..hybrid()
        };
        let add = |p: &mut Pair, n: u8, swarm_options| {
            let key = strims_crypto::key_from_seed(&[n; 32]);
            let options = WriterOptions { swarm_options, key };
            let (_, swarm) = Writer::new(options, t(0)).unwrap();
            p.seed.runner.add_swarm(swarm)
        };
        let first = p.seed.swarm;
        let others = [add(&mut p, 7, pull), add(&mut p, 8, admits)];
        let second = add(&mut p, 9, hybrid());
        assert_eq!(p.seed.runner.runs_uplink_meter(), runs);
        p.seed.runner.remove_swarm(first);
        assert_eq!(p.seed.runner.runs_uplink_meter(), runs);
        p.seed.runner.remove_swarm(second);
        assert!(!p.seed.runner.runs_uplink_meter());
        add(&mut p, 10, hybrid());
        assert_eq!(p.seed.runner.runs_uplink_meter(), runs);
        for k in others {
            p.seed.runner.remove_swarm(k);
        }
        assert_eq!(p.seed.runner.runs_uplink_meter(), runs);
        p.seed.runner.set_upload_meter(Main);
        assert!(!p.seed.runner.runs_uplink_meter());
    }
}

#[test]
fn the_uplink_meter_takes_every_byte_of_the_frames_and_the_childs_reports() {
    let mut p = metered_pair(UploadMeterKind::UplinkShadow);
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

#[test]
fn the_uplink_meter_reads_at_a_seed_alone_and_its_shadow_decides_nothing() {
    use UploadMeterKind::{Main, Uplink, UplinkShadow};
    let run = |kind| {
        let mut p = metered_pair(kind);
        for _ in 0..3 {
            pushed_munros(&mut p);
        }
        let stats = |n: &Node| n.runner.push_stats(n.swarm).unwrap();
        let (seed, leech) = (stats(&p.seed), stats(&p.leech));
        assert_eq!(p.seed.runner.uplink_reading().is_some(), kind != Main);
        assert_eq!(p.leech.runner.uplink_reading(), None);
        assert_eq!(leech.upload_metered, None);
        (p.frames, seed)
    };
    let (main, stats) = run(Main);
    assert_eq!(stats.upload_metered, None);
    assert!(stats.seed_budget > 0 && stats.seed_budget_capacity > 0);
    let (shadow, mut shadowed) = run(UplinkShadow);
    let read = shadowed.upload_metered.take().unwrap();
    assert!(read > 0);
    // Frame for frame, and what the node says of itself but the reading.
    assert_eq!(shadow, main);
    assert_eq!(shadowed, stats);
    let (_, stats) = run(Uplink);
    assert!(stats.upload_metered.is_some() && stats.seed_budget > 0);
    assert_eq!(stats.seed_latest_floor_ms, None);
}

/// What the schedulers are told of the seed's uplink meter: the reading its
/// budgets follow.
fn driven(p: &mut Pair) -> Option<f64> {
    p.seed.runner.upload_info(p.now).metered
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

#[test]
fn a_toggled_uplink_meter_goes_on_and_drives_while_it_is_asked_to() {
    use UploadMeterKind::{Main, Uplink, UplinkShadow};
    let mut p = metered_pair(Uplink);
    pushed_munros(&mut p);
    for (kind, drives) in [(UplinkShadow, false), (Uplink, true), (UplinkShadow, false)] {
        let before = (metered_inputs(&mut p), p.seed.runner.uplink_reading());
        assert_eq!(driven(&mut p), before.1.filter(|_| !drives), "{kind:?}");
        p.seed.runner.set_upload_meter(kind);
        // The same meter, whatever it decides.
        let after = (metered_inputs(&mut p), p.seed.runner.uplink_reading());
        assert_eq!(after, before, "{kind:?}");
        assert!(after.1.is_some());
        assert_eq!(driven(&mut p), after.1.filter(|_| drives), "{kind:?}");
        pushed_munros(&mut p);
        let units = metered_inputs(&mut p).links[0].units;
        assert!(units.iter().filter(|u| u.bytes > 0.0).count() > 3);
        let stats = p.seed.runner.push_stats(p.seed.swarm).unwrap();
        let reading = p.seed.runner.uplink_reading();
        assert_eq!(stats.upload_metered, reading.map(|r| r as u64));
    }
    // Turned off it goes, and turned on again it is another, with nothing.
    p.seed.runner.set_upload_meter(Main);
    assert_eq!(
        (driven(&mut p), p.seed.runner.uplink_reading()),
        (None, None)
    );
    p.seed.runner.set_upload_meter(Uplink);
    assert_eq!(
        (driven(&mut p), p.seed.runner.uplink_reading()),
        (None, None)
    );
    let i = metered_inputs(&mut p);
    assert_eq!((i.present, i.taken_10s), (1.0, 0.0));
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
    // has no record of. It reads, and with none that counts drives nothing.
    p.tick(100);
    assert!(p.seed.runner.uplink_reading().is_some());
    assert_eq!(driven(&mut p), None);
    let units = metered_inputs(&mut p).links[0].units;
    assert!(units.iter().all(|u| u.bytes == 0.0), "{units:?}");
    pushed_munros(&mut p);
    let i = metered_inputs(&mut p);
    assert_eq!(i.taken_10s, seeds_bytes(&p, from));
    let units = i.links[0].units.iter().filter(|u| u.bytes > 0.0);
    assert!(units.count() > 3, "{i:?}");
    assert!(driven(&mut p).is_some());
    assert_eq!(driven(&mut p), p.seed.runner.uplink_reading());
}

/// An uplink meter's link with a level, and no report, isn't blind.
#[test]
fn a_level_is_enough_for_an_uplink_meter_to_drive() {
    let mut p = metered_pair(UploadMeterKind::Uplink);
    p.leech.runner.set_push_read(false);
    pushed_munros(&mut p);
    assert!(p.seed.runner.uplink_reading().is_some());
    assert_eq!(driven(&mut p), None);
    let peer = p.seed.peer;
    p.seed.runner.set_peer_unsent(peer, None, p.now);
    assert_eq!(driven(&mut p), None);
    p.seed.runner.set_peer_unsent(peer, Some(0), p.now);
    assert_eq!(driven(&mut p), p.seed.runner.uplink_reading());
    // It has had one: a stretch without doesn't blind it, its going does.
    p.seed.runner.set_peer_unsent(peer, None, p.now);
    assert!(driven(&mut p).is_some());
    p.seed.runner.remove_peer(peer);
    assert!(p.seed.runner.uplink_reading().is_some());
    assert_eq!(driven(&mut p), None);
}

/// What the meter takes of data that answers requests is no push: of a seed
/// that gives no copy every byte, and no unit.
#[test]
fn the_uplink_meter_takes_answers_as_no_push() {
    let mut p = Pair::with(hybrid(), hybrid());
    p.seed.runner.set_push_read(true);
    p.seed
        .runner
        .set_upload_meter(UploadMeterKind::UplinkShadow);
    p.seed
        .runner
        .pin_seed_allocation(p.seed.swarm, Some(vec![vec![]]))
        .unwrap();
    p.tick(100);
    p.tick(100);
    pushed_munros(&mut p);
    let stats = p.seed.runner.swarm_stats(p.seed.swarm).unwrap();
    assert_eq!(stats.pushed_chunks, 0);
    let i = metered_inputs(&mut p);
    assert_eq!(i.taken_10s, seeds_bytes(&p, 0));
    // Ten munros a second, answered.
    assert!(i.taken_2s > 1.5 * 10.0 * MUNRO as f64, "{i:?}");
    assert_eq!((i.push_1s, i.links[0].push_1s), (0.0, 0.0));
    assert!(i.links[0].units.iter().all(|u| u.bytes == 0.0));
}

/// Of two swarms a node seeds the meter reads the pushes of both, by swarm
/// where their units' numbers are the same, and drives neither's budget: the
/// run is its shadow's. Nor does it one beside a swarm the node watches and
/// may relay, and one beside a swarm that only pulls it does.
#[test]
fn the_uplink_meter_drives_the_budget_of_a_lone_hybrid_swarm() {
    use UploadMeterKind::{Uplink, UplinkShadow};
    let two = || SwarmOptions {
        stream_count: 2,
        ..hybrid()
    };
    let run = |kind| {
        let mut p = metered_pair(kind);
        let key = strims_crypto::key_from_seed(&[5; 32]);
        let options = WriterOptions {
            swarm_options: two(),
            key: key.clone(),
        };
        let (mut writer, swarm) = Writer::new(options, p.now).unwrap();
        let ss = p.seed.runner.add_swarm(swarm);
        let swarm = Swarm::new(SwarmId::new(&key.public), two()).unwrap();
        let ls = p.leech.runner.add_swarm(swarm);
        let (sp, lp) = (p.seed.peer, p.leech.peer);
        p.seed.runner.run_swarm(sp, ss, 3, 4, p.now).unwrap();
        p.leech.runner.run_swarm(lp, ls, 4, 3, p.now).unwrap();
        p.tick(100);
        for s in 0..2 {
            let start = Bin(2 * u64::from(s));
            p.leech.runner.request_stream(lp, ls, s, start).unwrap();
        }
        p.tick(100);
        let data: Vec<u8> = (0..MUNRO as u64).map(byte).collect();
        for _ in 0..40 {
            p.write(1);
            p.seed.runner.write(ss, &mut writer, p.now, &data).unwrap();
            for _ in 0..5 {
                p.tick(20);
            }
        }
        (p, ss)
    };
    let (mut p, ss) = run(Uplink);
    let i = metered_inputs(&mut p);
    let link = &i.links[0];
    assert_eq!(i.taken_10s, seeds_bytes(&p, 0));
    assert!(link.push_1s > 0.9 * i.taken_2s / 2.0, "{i:?}");
    // Of ten munros a second and swarm: one swarm's would be no more.
    assert!(link.push_1s > 1.5 * 10.0 * MUNRO as f64, "{i:?}");
    let units = link.units.iter().filter(|u| u.bytes > 0.0);
    assert!((12..=22).contains(&units.count()), "{i:?}");
    let stats = |p: &Pair| {
        [p.seed.swarm, ss].map(|k| {
            let mut s = p.seed.runner.push_stats(k).unwrap();
            assert!(s.seed_budget > 0 && s.seed_budget_capacity > 0, "{s:?}");
            assert!(s.upload_metered.take().is_some());
            s
        })
    };
    assert_eq!(driven(&mut p), None);
    let (shadow, _) = run(UplinkShadow);
    assert_eq!(p.frames, shadow.frames);
    assert_eq!(stats(&p), stats(&shadow));
    // Alone again, or beside a swarm that pulls, it drives.
    p.seed.runner.remove_swarm(ss);
    assert!(driven(&mut p).is_some());
    let watch = |p: &mut Pair, n: u8, push_mode| {
        let key = strims_crypto::key_from_seed(&[n; 32]);
        let options = SwarmOptions {
            push_mode,
            ..options()
        };
        let swarm = Swarm::new(SwarmId::new(&key.public), options).unwrap();
        p.seed.runner.add_swarm(swarm)
    };
    let pulled = watch(&mut p, 6, PushMode::Off);
    assert!(driven(&mut p).is_some());
    let relayed = watch(&mut p, 7, PushMode::Hybrid);
    assert_eq!(driven(&mut p), None);
    p.seed.runner.remove_swarm(pulled);
    assert_eq!(driven(&mut p), None);
    p.seed.runner.remove_swarm(relayed);
    assert_eq!(driven(&mut p), p.seed.runner.uplink_reading());
    assert!(driven(&mut p).is_some());
}

/// A clock that steps back holds the runner's tick, and with it the meter's
/// reading, until it is past where it was. What the frames take meanwhile
/// counts then, and the reports of it.
#[test]
fn a_step_back_of_the_clock_holds_the_uplink_meters_reading() {
    let mut p = metered_pair(UploadMeterKind::Uplink);
    pushed_munros(&mut p);
    let reading = p.seed.runner.uplink_reading().unwrap();
    let (from, taken) = (p.frames.len(), metered_inputs(&mut p).taken_10s);
    p.now -= Duration::from_secs(2);
    for _ in 0..4 {
        pushed_one(&mut p);
        assert_eq!(p.seed.runner.uplink_reading(), Some(reading));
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
    assert_ne!(p.seed.runner.uplink_reading(), Some(reading));
    assert_eq!(driven(&mut p), p.seed.runner.uplink_reading());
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
    assert!(p.seed.runner.uplink_reading().is_some());
}
