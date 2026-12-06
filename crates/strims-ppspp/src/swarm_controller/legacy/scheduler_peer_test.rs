// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Scheduler tests over a mock peer queue: requests, stream subscriptions,
//! timeouts, the push/pull hybrid, and the bounds on peer input.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use super::push::seed::PushFate;
use super::*;
use crate::codec::{Announce, AnnounceEntry, AnnounceStream, Delays, Message, Reader};
use crate::upload_meter::{BusyReading, CapacityReading, UplinkReading};
use crate::{SwarmId, SwarmOptions};
use slotmap::SlotMap;
use std::collections::BTreeMap;
use strims_base::rng::det_rng;

/// What the busy time's meter reads of a node that wrote `written_peak` at its
/// most.
fn wrote(written_peak: f64) -> CapacityReading {
    CapacityReading::Busy(BusyReading {
        written_peak,
        ..Default::default()
    })
}

/// An uplink meter's reading, of units, or none.
fn uplink(capacity: Option<f64>) -> CapacityReading {
    CapacityReading::Uplink(UplinkReading {
        capacity,
        queue: false,
        shown: capacity.is_some(),
    })
}

/// A [`PeerTaskQueue`] that records the calls.
#[derive(Debug, Default)]
pub(crate) struct MockQueue {
    pub(crate) enqueued: Vec<(PeerKey, SwarmKey)>,
    pub(crate) enqueued_now: Vec<(PeerKey, SwarmKey)>,
    pub(crate) pushed: Vec<(PeerKey, Bin, PeerPriority)>,
    pub(crate) pushed_front: Vec<(PeerKey, Bin, PeerPriority)>,
    pub(crate) removed: Vec<(PeerKey, Bin, PeerPriority)>,
    pub(crate) removed_runner: Vec<PeerKey>,
    /// Every peer's queue is full: data is refused.
    pub(crate) full: bool,
}

impl PeerTaskQueue for MockQueue {
    fn enqueue(&mut self, peer: PeerKey, swarm: SwarmKey) {
        self.enqueued.push((peer, swarm));
    }
    fn enqueue_now(&mut self, peer: PeerKey, swarm: SwarmKey) {
        self.enqueued_now.push((peer, swarm));
    }
    fn push_data(
        &mut self,
        peer: PeerKey,
        _: SwarmKey,
        b: Bin,
        _: Time,
        pri: PeerPriority,
    ) -> bool {
        if self.full {
            return false;
        }
        self.pushed.push((peer, b, pri));
        true
    }
    fn push_answer(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
        _: usize,
    ) -> bool {
        self.push_data(peer, swarm, b, t, pri)
    }
    fn covers_data(&self, _: PeerKey, _: SwarmKey, _: Bin, _: PeerPriority) -> bool {
        false
    }
    fn data_time(&self, _: PeerKey, _: SwarmKey, _: Bin, _: PeerPriority) -> Option<Time> {
        None
    }
    fn remove_data_before(
        &mut self,
        _: PeerKey,
        _: SwarmKey,
        _: Bin,
        _: PeerPriority,
        _: impl FnMut(Bin, u32, Time),
    ) {
    }
    fn push_front_data(&mut self, peer: PeerKey, _: SwarmKey, b: Bin, _: Time, pri: PeerPriority) {
        self.pushed_front.push((peer, b, pri));
    }
    fn remove_data(&mut self, peer: PeerKey, _: SwarmKey, b: Bin, pri: PeerPriority) {
        self.removed.push((peer, b, pri));
    }
    fn remove_runner(&mut self, peer: PeerKey, _: SwarmKey) {
        self.removed_runner.push(peer);
    }
}

pub(crate) fn now() -> Time {
    Time::from_unix_millis(1_700_000_000_000)
}

pub(crate) struct Fixture {
    pub(crate) swarm: Swarm,
    pub(crate) sched: PeerSwarmScheduler,
    pub(crate) peers: Vec<PeerKey>,
}

/// A fresh swarm with `options` and a scheduler for it, with four peer
/// keys.
pub(crate) fn fixture(options: SwarmOptions) -> Fixture {
    let key = strims_crypto::key_from_seed(&[5; 32]);
    fixture_with(Swarm::new(SwarmId::new(&key.public), options).unwrap())
}

/// A scheduler for `swarm`, with four peer keys.
fn fixture_with(swarm: Swarm) -> Fixture {
    fixture_peers(swarm, 4)
}

/// A scheduler for `swarm`, with `n` peer keys.
fn fixture_peers(swarm: Swarm, n: usize) -> Fixture {
    let mut keys: SlotMap<SwarmKey, ()> = SlotMap::with_key();
    let key = keys.insert(());
    let mut peers: SlotMap<PeerKey, ()> = SlotMap::with_key();
    let peers = (0..n).map(|_| peers.insert(())).collect();
    let sched = PeerSwarmScheduler::new(&swarm, key, &mut det_rng(1), now());
    Fixture {
        swarm,
        sched,
        peers,
    }
}

/// Options for the pull scheduler's tests: the mechanisms they test run
/// without push.
fn pull() -> SwarmOptions {
    SwarmOptions {
        push_mode: PushMode::Off,
        ..Default::default()
    }
}

fn eight_streams() -> SwarmOptions {
    SwarmOptions {
        stream_count: 8,
        ..pull()
    }
}

/// The messages in a channel payload written by `f`.
fn written(
    f: impl FnOnce(&mut MeteredWriter<'_>),
    cfg: crate::codec::ReaderConfig,
) -> Vec<Message<'static>> {
    let mut buf = vec![0u8; 16 * 1024];
    let mut cw = MeteredWriter::new(&mut buf, 1);
    f(&mut cw);
    let mut m = ChannelMetrics::default();
    let (n, _) = cw.finish(&mut m);
    let buf: &'static [u8] = Box::leak(buf.into_boxed_slice());
    let mut out = vec![];
    for c in crate::codec::FrameReader::new(&buf[..n]) {
        let (_, payload) = c.unwrap();
        for msg in Reader::new(cfg, payload) {
            out.push(msg.unwrap());
        }
    }
    out
}

use crate::channel::ChannelMetrics;

#[test]
fn channel_start_queues_it_and_close_removes_it() {
    let mut f = fixture(eight_streams());
    let mut q = MockQueue::default();
    let p = f.peers[0];
    f.sched.add_channel(p, &[], now(), &mut q);
    assert!(f.sched.channels.contains_key(&p));
    assert_eq!(q.enqueued.len(), 1);

    f.sched.close_channel(p, &f.swarm, now(), &mut q);
    assert_eq!(
        q.removed_runner,
        vec![p],
        "expected peer removeRunner to be called"
    );
    assert!(f.sched.channels.is_empty());
}

#[test]
fn stream_subscription_marks_its_bins_requested() {
    let mut f = fixture(eight_streams());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);

    let peer_have_bin = Bin::new(6, 0);
    let request_bin = Bin::new(5, 0);
    let have_bin = Bin::new(5, 0);
    let stream = 0;
    let start_bin = request_bin.base_right().layer_right();

    f.sched.channels[&p].peer_have_bins.set(peer_have_bin);
    f.sched.s.request_bins.set(request_bin);
    f.sched.s.have_bins.set(have_bin);
    f.sched.s.announce_bins.set(have_bin);
    f.sched.s.peer_max_have_bin = peer_have_bin.base_right();
    f.sched.s.have_bin_max = have_bin.base_right();

    assert!(f.sched.do_stream_sub(p, stream, start_bin));

    assert_eq!(
        f.sched.channels[&p].request_streams[0], start_bin,
        "expected channel scheduler start stream to be set after sub"
    );
    let filled: Vec<Bin> = f.sched.s.request_bins.iterate_filled().collect();
    assert_eq!(
        filled,
        [31, 64, 80, 96, 112].map(Bin).to_vec(),
        "expected requested bins to be filled for stream bins after sub"
    );

    f.sched.consume(Bin(64), now(), &f.swarm, &mut q);
    f.sched.handle_data(
        p,
        Bin(64),
        Time::NIL,
        None,
        true,
        true,
        now(),
        Bin(0),
        &mut q,
    );

    assert!(
        f.sched
            .cancel_stream_sub(p, stream, &f.swarm, now(), &mut q)
    );

    let filled: Vec<Bin> = f.sched.s.request_bins.iterate_filled().collect();
    assert_eq!(
        filled,
        [31, 64].map(Bin).to_vec(),
        "expected unreceived bins to be filled for stream bins after unsub"
    );
}

#[test]
fn channel_requests_peer_have() {
    let mut f = fixture(eight_streams());
    let mut q = MockQueue::default();
    let p = f.peers[0];
    f.sched.add_channel(p, &[], now(), &mut q);
    f.sched.handle_handshake(p, 16 * 1024);

    let have_bin = Bin::new(6, 0);
    assert!(f.sched.handle_have(p, have_bin, now()));

    q.enqueued.clear();
    f.sched.handle_message_end(p, now(), &mut q);
    assert!(!q.enqueued.is_empty());

    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let msgs = written(|cw| sched.write(p, now(), swarm, cw, true).unwrap(), cfg);
    let requests: Vec<Bin> = msgs
        .iter()
        .filter_map(|m| match m {
            Message::Request(r) => Some(r.bin),
            _ => None,
        })
        .collect();
    assert!(!requests.is_empty(), "{msgs:?}");
    assert!(requests.iter().all(|&b| have_bin.contains(b)));
}

#[test]
fn first_write_sends_handshake_and_ping() {
    let mut f = fixture(eight_streams());
    let mut q = MockQueue::default();
    let p = f.peers[0];
    f.sched.add_channel(p, &[], now(), &mut q);
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let msgs = written(|cw| sched.write(p, now(), swarm, cw, true).unwrap(), cfg);
    assert!(matches!(msgs[0], Message::Ping(_)));
    assert!(matches!(msgs[1], Message::Handshake(_)));
    // Pings at most once a second.
    let msgs = written(|cw| sched.write(p, now(), swarm, cw, true).unwrap(), cfg);
    assert!(msgs.is_empty(), "{msgs:?}");
}

fn ready_channel(f: &mut Fixture, q: &mut MockQueue) -> PeerKey {
    let p = f.peers[0];
    f.sched.add_channel(p, &[1], now(), q);
    f.sched.handle_handshake(p, 1 << 16);
    p
}

#[test]
fn huge_have_costs_a_bounded_walk() {
    // One HAVE for a layer-40 bin must not walk its 2^40 chunks. The
    // hybrid walks a HAVE's new bins for its per-stream lag; an unbounded
    // walk would not finish.
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);

    assert!(f.sched.handle_have(p, Bin::new(40, 3), now()));
    let c = &f.sched.channels[&p];
    assert_eq!(c.peer_max_have_bin, Bin::new(40, 3).base_right());
    // Only the last windows are tracked.
    let lo = f.sched.s.history_start(c.peer_max_have_bin);
    assert!(c.peer_have_bins.filled_at(Bin(lo.0)));
    assert!(c.peer_have_bins.empty_at(Bin(lo.0 - 2)));

    // Bins outside the bin space are refused.
    assert!(!f.sched.handle_have(p, Bin::ALL, now()));
    assert!(!f.sched.handle_have(p, Bin::NONE, now()));
    assert!(!f.sched.handle_have(p, MAX_BIN, now()));
}

#[test]
fn a_far_have_leaves_a_seeds_publish_times() {
    // A seed's bin times are its publish times: a HAVE far past the
    // stream's head prunes none of them.
    let mut f = fixture(SwarmOptions {
        scheduling_method: SchedulingMethod::SEED,
        ..hybrid(1)
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.s.set_bin_time(Bin::new(6, 0), now());
    assert!(
        f.sched
            .handle_have(p, Bin(1 << 40), now() + Duration::from_millis(10))
    );
    assert!(
        f.sched
            .handle_have(p, Bin(0), now() + Duration::from_millis(80))
    );
    assert_eq!(f.sched.s.bin_time(Bin(0)), now());
    assert_eq!(f.sched.s.bin_times_max, Bin::new(6, 0).base_right());
}

#[test]
fn sent_chunks_count_pushes_and_distinct_chunks() {
    let mut f = fixture(hybrid(1));
    let ms = Duration::from_millis;
    let t = now();
    f.sched
        .s
        .count_sent(Bin::new(1, 0), PeerPriority::High, t, t + ms(30));
    f.sched
        .s
        .count_sent(Bin(2), PeerPriority::Low, t, t + ms(5));
    f.sched
        .s
        .count_sent(Bin(4), PeerPriority::Low, t, t + ms(500));
    let st = f.sched.stats();
    assert_eq!(
        (st.chunks_sent, st.pushed_chunks, st.distinct_chunks_sent),
        (4, 2, 3)
    );
    assert_eq!((st.push_wait.count(), st.answer_wait.count()), (1, 2));
    let p = st.push_wait.percentile(50.0).unwrap();
    assert!((ms(30)..=ms(36)).contains(&p), "{p}");
}

#[test]
fn have_flood_is_bounded() {
    let mut f = fixture(SwarmOptions {
        live_window: 1 << 10,
        ..pull()
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let mut rng = det_rng(7);
    use rand_core::Rng;
    for i in 0..20_000u64 {
        // Scattered bins, far jumps forward and back, all layers.
        let layer = rng.next_u64() % 60;
        let off = rng.next_u64() >> (layer + 3);
        let b = Bin::new(layer, off);
        f.sched
            .handle_have(p, b, now() + Duration::from_millis(i as i64));
    }
    let stats = f.sched.channel_stats(p).unwrap();
    let s = f.sched.stats();
    assert!(s.bin_time_nodes < 16 * 1024, "{s:?}");
    assert!(stats.peer_have_map_size < 4096, "{stats:?}");
}

#[test]
fn unsolicited_stream_open_is_ignored() {
    let mut f = fixture(eight_streams());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    // An accepted source has every bin of the stream the peers announce
    // expected from it and never requested, so only a peer we asked may
    // become one.
    assert_eq!(
        f.sched
            .handle_stream_open(p, 0, Bin(0), now(), &mut MockQueue::default()),
        Ok(StreamOpenOutcome::Rejected)
    );
    assert_eq!(f.sched.stats().stream_sources, 0);

    // A solicited open is accepted.
    assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
    assert_eq!(
        f.sched
            .handle_stream_open(p, 0, Bin(16), now(), &mut MockQueue::default()),
        Ok(StreamOpenOutcome::Accepted)
    );
    assert_eq!(f.sched.stats().stream_sources, 1);
    // ... and the source's HAVEs mark the stream's bins requested.
    f.sched.handle_have(p, Bin::new(4, 1), now());
    assert!(f.sched.s.request_bins.filled_at(Bin(16)));
    assert!(f.sched.s.request_bins.empty_at(Bin(18)));
    // Closing it releases them.
    assert_eq!(
        f.sched
            .handle_stream_close(p, 0, Bin(0), now(), &mut MockQueue::default()),
        Ok(())
    );
    assert!(f.sched.s.request_bins.empty_at(Bin(16)));
    assert_eq!(f.sched.stats().stream_sources, 0);
}

#[test]
fn stream_close_keeps_chunks_requested_from_other_channels() {
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let o = add_ready(&mut f, &mut q, 1);
    f.sched.s.first_chunk_set = true;
    f.sched.handle_have(o, Bin::new(1, 0), now());
    assert_eq!(requests_at(&mut f, o, now()), vec![Bin(0), Bin(2)]);

    // The source gets only what nobody was asked for.
    assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
    f.sched.handle_have(p, Bin::new(2, 0), now());
    assert!(f.sched.s.request_bins.filled_at(Bin::new(2, 0)));

    f.sched
        .handle_stream_close(p, 0, Bin(0), now(), &mut q)
        .unwrap();
    let r = &f.sched.s.request_bins;
    assert!(r.filled_at(Bin(0)) && r.filled_at(Bin(2)));
    assert!(r.empty_at(Bin(4)) && r.empty_at(Bin(6)));
    assert_eq!(f.sched.stats().stream_sources, 0);
}

#[test]
fn stream_close_from_a_replaced_source_keeps_the_new_one() {
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let a = ready_channel(&mut f, &mut q);
    let b = add_ready(&mut f, &mut q, 1);
    assert!(f.sched.do_stream_sub(a, 0, Bin(0)));
    assert!(f.sched.do_stream_sub(b, 0, Bin(4)));
    f.sched.handle_have(b, Bin::new(2, 0), now());
    assert!(f.sched.s.request_bins.filled_at(Bin::new(1, 1)));

    f.sched
        .handle_stream_close(a, 0, Bin(0), now(), &mut q)
        .unwrap();
    assert!(f.sched.s.request_bins.filled_at(Bin::new(1, 1)));
    assert_eq!(f.sched.s.streams[0].source.map(|src| src.channel), Some(b));
    assert_eq!(f.sched.stats().stream_sources, 1);

    f.sched
        .handle_stream_close(b, 0, Bin(0), now(), &mut q)
        .unwrap();
    assert!(f.sched.s.request_bins.empty_at(Bin::new(1, 1)));
    assert_eq!(f.sched.stats().stream_sources, 0);
}

#[test]
fn invalid_data_hands_a_source_chunk_to_pull() {
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let o = add_ready(&mut f, &mut q, 1);
    f.sched.s.first_chunk_set = true;
    assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
    f.sched.handle_have(p, Bin::new(1, 0), now());
    f.sched
        .handle_data(p, Bin(2), now(), None, false, false, now(), Bin(0), &mut q);
    assert!(f.sched.s.request_bins.empty_at(Bin(2)));
    f.sched.handle_have(o, Bin::new(1, 0), now());
    assert_eq!(requests_at(&mut f, o, now()), vec![Bin(2)]);

    // The source's close leaves the pull request alone.
    f.sched
        .handle_stream_close(p, 0, Bin(0), now(), &mut q)
        .unwrap();
    assert!(f.sched.s.request_bins.filled_at(Bin(2)));
    assert!(f.sched.s.request_bins.empty_at(Bin(0)));
}

#[test]
fn invalid_streams_are_errors() {
    let mut f = fixture(eight_streams());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let e = Err(ControlError::InvalidStream(8));
    assert_eq!(
        f.sched
            .handle_stream_request(p, 8, Bin(0), Bin(0), now(), &mut q)
            .map(|_| ()),
        e
    );
    assert_eq!(f.sched.handle_stream_cancel(p, 8, now()), e);
    assert_eq!(
        f.sched
            .handle_stream_open(p, 8, Bin(0), now(), &mut MockQueue::default())
            .map(|_| ()),
        e
    );
    assert_eq!(
        f.sched
            .handle_stream_close(p, 8, Bin(0), now(), &mut MockQueue::default()),
        e
    );
}

#[test]
fn stream_request_pushes_stream_bins() {
    let mut f = fixture(eight_streams());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.s.have_bins.set(Bin::new(5, 0));
    f.sched.s.announce_bins.set(Bin::new(5, 0));
    f.sched.s.have_bin_max = Bin::new(5, 0).base_right();
    assert_eq!(
        f.sched
            .handle_stream_request(p, 3, Bin(0), Bin(0), now(), &mut q),
        Ok(true)
    );
    let pushed: Vec<Bin> = q.pushed.iter().map(|&(_, b, _)| b).collect();
    // chunks 3, 11, 19, 27
    assert_eq!(pushed, [6, 22, 38, 54].map(Bin).to_vec());
    assert!(
        q.pushed
            .iter()
            .all(|&(_, _, pri)| pri == PeerPriority::High)
    );
    // A repeated request from the same start pushes nothing again.
    q.pushed.clear();
    assert_eq!(
        f.sched
            .handle_stream_request(p, 3, Bin(0), Bin(0), now(), &mut q),
        Ok(true)
    );
    assert!(q.pushed.is_empty(), "{:?}", q.pushed);
    // New chunks of the stream are pushed as they arrive.
    q.pushed.clear();
    f.sched.consume(Bin::new(3, 4), now(), &f.swarm, &mut q);
    let pushed: Vec<Bin> = q.pushed.iter().map(|&(_, b, _)| b).collect();
    assert_eq!(pushed, [70].map(Bin).to_vec());
}

#[test]
fn a_parent_with_nothing_stored_opens_where_asked() {
    // Before a read offset the tail is NONE; the open starts at the
    // requested bin.
    for options in [eight_streams(), hybrid(8)] {
        let mut f = fixture(options);
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        assert_eq!(
            f.sched
                .handle_stream_request(p, 3, Bin(6), Bin::NONE, now(), &mut q),
            Ok(true)
        );
        let opens: Vec<Message> = next_messages(&mut f, p, now())
            .into_iter()
            .filter(|m| matches!(m, Message::StreamOpen(_)))
            .collect();
        assert_eq!(
            opens,
            vec![Message::StreamOpen(crate::codec::StreamOpen {
                stream: 3,
                bin: Bin(6)
            })]
        );
    }
}

#[test]
fn stream_requests_walk_at_most_a_window_without_a_read_offset() {
    // A node holding chunks far into the stream but no read offset (its
    // tail is NONE) gets a request from bin 0: the open starts a window
    // behind its newest chunk, and pushes at most a window of the stream.
    let mut f = fixture(eight_streams());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let far = Bin::new(0, 1 << 40);
    f.sched.s.have_bins.set(Bin::new(10, (1 << 40) >> 10));
    f.sched.s.announce_bins.set(Bin::new(10, (1 << 40) >> 10));
    f.sched.s.have_bin_max = far;
    assert_eq!(
        f.sched
            .handle_stream_request(p, 3, Bin(0), Bin::NONE, now(), &mut q),
        Ok(true)
    );
    let window = f.sched.s.window as usize;
    assert!(q.pushed.len() <= window / 8 + 1, "{}", q.pushed.len());
    let opens: Vec<Bin> = next_messages(&mut f, p, now())
        .into_iter()
        .filter_map(|m| match m {
            Message::StreamOpen(o) => Some(o.bin),
            _ => None,
        })
        .collect();
    assert_eq!(opens, vec![Bin(far.0 - f.sched.s.live_window.0)]);
}

#[test]
fn an_open_at_none_starts_where_we_asked() {
    // A parent with nothing stored opens at its tail, NONE: honest input,
    // read as an open from where we asked.
    for options in [eight_streams(), hybrid(8)] {
        let mut f = fixture(options);
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        assert!(f.sched.do_stream_sub(p, 0, Bin(16)));
        assert_eq!(
            f.sched.handle_stream_open(p, 0, Bin::NONE, now(), &mut q),
            Ok(StreamOpenOutcome::Accepted)
        );
        assert_eq!(f.sched.channels[&p].request_streams[0], Bin(16));
        // Unrequested, it is still rejected.
        assert_eq!(
            f.sched.handle_stream_open(p, 1, Bin::NONE, now(), &mut q),
            Ok(StreamOpenOutcome::Rejected)
        );
    }
}

#[test]
fn pong_needs_an_outstanding_ping() {
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    // Nonce 0 before any ping isn't a round trip (it would be one since
    // 1970).
    f.sched.handle_pong(p, 0, now());
    let c = &f.sched.channels[&p].controller;
    assert_eq!(c.request_timeout(), Duration::SECOND);
    assert_eq!(c.rtt(), Duration::ZERO);

    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let msgs = written(|cw| sched.write(p, now(), swarm, cw, true).unwrap(), cfg);
    let Message::Ping(ping) = msgs[0] else {
        panic!("{msgs:?}")
    };
    f.sched
        .handle_pong(p, ping.nonce, now() + Duration::from_millis(40));
    let c = &f.sched.channels[&p].controller;
    assert_eq!(c.rtt(), Duration::from_millis(40));
    // A repeat is ignored.
    f.sched
        .handle_pong(p, ping.nonce, now() + Duration::from_secs(30));
    let c = &f.sched.channels[&p].controller;
    assert_eq!(c.rtt(), Duration::from_millis(40));
}

#[test]
fn a_superseded_ping_skips_the_controller() {
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let cfg = f.swarm.reader_config();
    let mut nonces = Vec::new();
    for at in [now(), now() + PING_INTERVAL + Duration::from_millis(100)] {
        let (sched, swarm) = (&mut f.sched, &f.swarm);
        let msgs = written(|cw| sched.write(p, at, swarm, cw, true).unwrap(), cfg);
        let Message::Ping(ping) = msgs[0] else {
            panic!("{msgs:?}")
        };
        nonces.push(ping.nonce);
    }
    let back = now() + Duration::from_millis(2500);
    f.sched.handle_pong(p, nonces[0], back);
    assert_eq!(f.sched.channels[&p].controller.rtt(), Duration::ZERO);
    f.sched.handle_pong(p, nonces[1], back);
    assert_eq!(
        f.sched.channels[&p].controller.rtt(),
        Duration::from_millis(1400)
    );
}

#[test]
fn requests_are_bounded_by_the_window() {
    let mut f = fixture(SwarmOptions {
        live_window: 256,
        ..pull()
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.s.first_chunk_set = true;
    f.sched.handle_have(p, Bin::new(8, 0), now());
    // A huge congestion window.
    for _ in 0..200 {
        f.sched.channels[&p].controller.add_delay_sample(
            Duration::from_millis(-1_000_000_000),
            1 << 40,
            now(),
        );
        f.sched.channels[&p].controller.digest_delay_samples(now());
    }
    let cfg = f.swarm.reader_config();
    let mut total = 0;
    for i in 0..4 {
        let (sched, swarm) = (&mut f.sched, &f.swarm);
        let msgs = written(
            |cw| {
                let _ = sched.write(p, now() + Duration::from_millis(i), swarm, cw, true);
            },
            cfg,
        );
        total += msgs
            .iter()
            .filter(|m| matches!(m, Message::Request(_)))
            .count();
        // Bins come back as un-requested.
        f.sched.s.request_bins = Map::new();
    }
    assert!(total <= 256, "{total}");
    assert!(f.sched.channels[&p].request_bins.len() <= 256);
}

#[test]
fn reset_forgets_peer_positions() {
    // A reset forgets the peers' newest HAVEs and stream requests: a new
    // stream starts at bin 0 and must be requested from there.
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.handle_have(p, Bin::new(10, 50), now());
    f.sched.reset(now(), &mut q);
    assert_eq!(f.sched.channels[&p].peer_max_have_bin, Bin(0));
    assert_eq!(f.sched.s.peer_max_have_bin, Bin(0));
    assert_eq!(f.sched.channels[&p].request_streams[0], Bin::NONE);
    assert!(!f.sched.channels[&p].handshake_received);
    assert_eq!(q.enqueued_now.len(), 1);
}

#[test]
fn time_outs_cancel_and_release() {
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.s.first_chunk_set = true;
    f.sched.handle_have(p, Bin::new(2, 0), now());
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let msgs = written(|cw| sched.write(p, now(), swarm, cw, true).unwrap(), cfg);
    let n = msgs
        .iter()
        .filter(|m| matches!(m, Message::Request(_)))
        .count();
    assert_eq!(n, 4);
    assert!(f.sched.s.request_bins.filled_at(Bin::new(2, 0)));

    // Past the congestion timeout the bins are cancelled and requestable.
    let later = now() + Duration::from_secs(2);
    let mut swarm = f.swarm;
    f.sched.run(later, &mut swarm, &mut q);
    assert!(f.sched.s.request_bins.empty_at(Bin::new(2, 0)));
    let msgs = written(|cw| f.sched.write(p, later, &swarm, cw, true).unwrap(), cfg);
    let cancels: Vec<_> = msgs
        .iter()
        .filter_map(|m| match m {
            Message::Cancel(c) => Some(c.bin),
            _ => None,
        })
        .collect();
    assert_eq!(cancels, vec![Bin::new(2, 0)]);
}

/// Asks `p` (and with `rival` then `o`, the chunk released to it as the
/// test's scaffold) for chunks 0..=3 at `now()`, and times them out at the
/// returned time.
fn time_out_asks(f: &mut Fixture, q: &mut MockQueue, p: PeerKey, o: PeerKey, rival: bool) -> Time {
    f.sched.set_request_log(true);
    f.sched.s.first_chunk_set = true;
    let cfg = f.swarm.reader_config();
    let asked = |f: &mut Fixture, peer: PeerKey| {
        f.sched.handle_have(peer, Bin::new(2, 0), now());
        let (sched, swarm) = (&mut f.sched, &f.swarm);
        let msgs = written(|cw| sched.write(peer, now(), swarm, cw, true).unwrap(), cfg);
        assert!(
            msgs.iter()
                .any(|m| matches!(m, Message::Request(r) if r.bin == Bin(0)))
        );
    };
    asked(f, p);
    if rival {
        f.sched.s.request_bins.reset(Bin::new(2, 0));
        asked(f, o);
    }
    let expired = now() + Duration::from_secs(2);
    f.sched.run(expired, &mut f.swarm, q);
    for (peer, timed_out) in [(p, true), (o, rival)] {
        let c = &f.sched.channels[&peer];
        assert!(c.request_times.get(Bin(0)).is_none());
        assert_eq!(c.expired.get(&Bin(0)), timed_out.then_some(&expired));
    }
    expired
}

/// The held log names a chunk a peer sends after our request of it timed
/// out an answer within [`REQUEST_BACKOFF`] of the timeout, both ends in,
/// whomever we asked since and whichever other peer's request timed out
/// with it, and other data past that, or from a peer whose request didn't
/// time out.
#[test]
fn a_late_answer_is_held_as_an_answer_within_the_backoff() {
    use log::HeldHow::{Answer, Other};
    let ms = Duration::from_millis;
    // How late the data comes; whether o was asked too, timing out with
    // p, or after p's timeout; and whether o sends it.
    for (late, rival, asked_o, from_o, how) in [
        (ms(0), false, false, false, Answer),
        (REQUEST_BACKOFF, false, false, false, Answer),
        (REQUEST_BACKOFF + ms(1), false, false, false, Other),
        (ms(0), false, true, false, Answer),
        (ms(0), false, false, true, Other),
        (ms(0), true, false, true, Answer),
        (ms(0), true, false, false, Answer),
        (REQUEST_BACKOFF + ms(1), true, false, true, Other),
    ] {
        let mut f = fixture(pull());
        let mut q = MockQueue::default();
        let p = add_ready(&mut f, &mut q, 0);
        let o = add_ready(&mut f, &mut q, 1);
        let expired = time_out_asks(&mut f, &mut q, p, o, rival);
        let cfg = f.swarm.reader_config();
        if asked_o {
            f.sched.handle_have(o, Bin::new(2, 0), expired);
            let msgs = written(
                |cw| f.sched.write(o, expired, &f.swarm, cw, true).unwrap(),
                cfg,
            );
            assert!(
                msgs.iter()
                    .any(|m| matches!(m, Message::Request(r) if r.bin == Bin(0)))
            );
        }
        let at = expired + late;
        let from = if from_o { o } else { p };
        f.sched.consume(Bin(0), at, &f.swarm, &mut q);
        f.sched
            .handle_data(from, Bin(0), at, None, true, true, at, Bin(0), &mut q);
        let held = f.sched.take_held();
        let h = held.iter().find(|h| h.bin == Bin(0)).unwrap();
        let last = if rival || asked_o { o } else { p };
        assert_eq!(h.last_ask.map(|(peer, _)| peer), Some(last));
        assert_eq!(
            (h.peer, h.how),
            (Some(from), how),
            "{late:?} {rival} {asked_o} {from_o}"
        );
    }
}

/// A late answer from the stream's open parent is an answer, not a push.
#[test]
fn a_late_answer_from_the_parent_is_held_as_an_answer() {
    use log::HeldHow::{Answer, Push};
    for (late, how) in [
        (Duration::ZERO, Answer),
        (REQUEST_BACKOFF + Duration::MILLISECOND, Push),
    ] {
        let mut f = fixture(hybrid(1));
        let mut q = MockQueue::default();
        let p = add_ready(&mut f, &mut q, 0);
        let o = add_ready(&mut f, &mut q, 1);
        let expired = time_out_asks(&mut f, &mut q, p, o, false);
        assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
        assert_eq!(
            f.sched.handle_stream_open(p, 0, Bin(0), expired, &mut q),
            Ok(StreamOpenOutcome::Accepted)
        );
        assert_eq!(f.sched.push_stats().parents, vec![Some(p)]);
        let at = expired + late;
        f.sched.consume(Bin(0), at, &f.swarm, &mut q);
        f.sched
            .handle_data(p, Bin(0), at, None, true, true, at, Bin(0), &mut q);
        let held = f.sched.take_held();
        let h = held.iter().find(|h| h.bin == Bin(0)).unwrap();
        assert_eq!(
            (h.peer, h.parent, h.how),
            (Some(p), Some(p), how),
            "{late:?}"
        );
    }
}

#[test]
fn gc_keeps_request_times_before_the_read_offset() {
    // Before the read offset is set `store.next()` is NONE; GC must not
    // prune request times there, or the answers would no longer count as
    // acks.
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.handle_have(p, Bin::new(2, 0), now());
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let msgs = written(|cw| sched.write(p, now(), swarm, cw, true).unwrap(), cfg);
    assert!(msgs.iter().any(|m| matches!(m, Message::Request(_))));
    let before = f.sched.channels[&p].request_times.size();
    assert!(before > 0);
    assert_eq!(f.swarm.store().next(), Bin::NONE);
    f.sched.gc(&f.swarm, now());
    assert_eq!(f.sched.channels[&p].request_times.size(), before);
}

#[test]
fn unanswered_requests_filled_elsewhere_leave_the_flight() {
    // A request the peer never answers, for a chunk that arrives from
    // elsewhere first (a push), times out with the chunk already stored.
    // It must leave the flight without a loss: two such requests stuck in
    // flight would fill the minimum window and stop the channel.
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let other = f.peers[1];
    f.sched.add_channel(other, &[], now(), &mut q);
    f.sched.handle_handshake(other, 1 << 16);
    f.sched.s.first_chunk_set = true;
    f.sched.handle_have(p, Bin::new(1, 0), now());
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let msgs = written(|cw| sched.write(p, now(), swarm, cw, true).unwrap(), cfg);
    let requested: Vec<Bin> = msgs
        .iter()
        .filter_map(|m| match m {
            Message::Request(r) => Some(r.bin),
            _ => None,
        })
        .collect();
    assert_eq!(requested, vec![Bin(0), Bin(2)]);
    assert_eq!(f.sched.channels[&p].controller.in_flight(), 2048);

    // Bin 0 is answered by `p` (acked); bin 2 comes from the other peer.
    f.sched.consume(Bin(0), now(), &f.swarm, &mut q);
    f.sched
        .handle_data(p, Bin(0), now(), None, true, true, now(), Bin(0), &mut q);
    f.sched.handle_message_end(p, now(), &mut q);
    f.sched.consume(Bin(2), now(), &f.swarm, &mut q);
    f.sched.handle_data(
        other,
        Bin(2),
        now(),
        None,
        true,
        true,
        now(),
        Bin(0),
        &mut q,
    );
    // A duplicate answer from `p` doesn't ack twice.
    f.sched
        .handle_data(p, Bin(0), now(), None, true, false, now(), Bin(0), &mut q);
    f.sched.handle_message_end(p, now(), &mut q);
    assert_eq!(f.sched.channels[&p].controller.in_flight(), 1024);

    // Past the timeout nothing is left in flight, and nothing was lost:
    // no CANCEL, no backoff.
    let later = now() + Duration::from_secs(2);
    let mut swarm = f.swarm;
    f.sched.run(later, &mut swarm, &mut q);
    let c = &f.sched.channels[&p];
    assert_eq!(c.controller.in_flight(), 0);
    assert!(c.cancel_bins.is_empty());
    assert!(c.backoff_bins.is_empty());
}

#[test]
fn requests_pruned_behind_the_store_leave_the_flight() {
    // A request filled elsewhere whose time GC prunes (the store moved past
    // it) before its deadline: the deadline can't settle it, so the prune
    // must. Stranded flight accumulates until it fills the window, and a
    // channel whose flight never drains stops requesting for good.
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let other = f.peers[1];
    f.sched.add_channel(other, &[], now(), &mut q);
    f.sched.handle_handshake(other, 1 << 16);
    f.sched.s.first_chunk_set = true;
    f.swarm.set_offset(Bin(0));
    f.sched.handle_have(p, Bin::new(1, 0), now());
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let msgs = written(|cw| sched.write(p, now(), swarm, cw, true).unwrap(), cfg);
    assert_eq!(
        msgs.iter()
            .filter(|m| matches!(m, Message::Request(_)))
            .count(),
        2
    );
    assert_eq!(f.sched.channels[&p].controller.in_flight(), 2048);

    // Both chunks come from the other peer and fill the store past them.
    let chunk = vec![0u8; f.swarm.options().chunk_size];
    for b in [Bin(0), Bin(2)] {
        f.swarm.publish(b, &chunk).unwrap();
        f.sched.consume(b, now(), &f.swarm, &mut q);
        f.sched
            .handle_data(other, b, now(), None, true, true, now(), Bin(0), &mut q);
    }
    assert_eq!(f.swarm.store().next(), Bin(4));
    f.sched.gc(&f.swarm, now());
    assert_eq!(f.sched.channels[&p].controller.in_flight(), 0);

    let later = now() + Duration::from_secs(2);
    let mut swarm = f.swarm;
    f.sched.run(later, &mut swarm, &mut q);
    let c = &f.sched.channels[&p];
    assert_eq!(c.controller.in_flight(), 0);
    assert!(c.backoff_bins.is_empty());
}

#[test]
fn a_chunk_asked_of_a_peer_isnt_asked_of_it_again() {
    // Invalid data from another peer releases a chunk this channel has a
    // request out for. Asked for it again, the channel would keep the
    // second request's bytes in its flight once the chunk came.
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let o = add_ready(&mut f, &mut q, 1);
    f.sched.s.first_chunk_set = true;
    f.sched.handle_have(p, Bin::new(1, 0), now());
    assert_eq!(requests_at(&mut f, p, now()), vec![Bin(0), Bin(2)]);
    assert_eq!(f.sched.channels[&p].controller.in_flight(), 2048);
    f.sched
        .handle_data(o, Bin(0), now(), None, false, false, now(), Bin(0), &mut q);
    assert!(f.sched.s.request_bins.empty_at(Bin(0)));

    let later = now() + Duration::from_millis(100);
    assert_eq!(requests_at(&mut f, p, later), vec![]);
    assert_eq!(f.sched.channels[&p].controller.in_flight(), 2048);
    for b in [Bin(0), Bin(2)] {
        f.sched.consume(b, later, &f.swarm, &mut q);
        f.sched
            .handle_data(p, b, later, None, true, true, later, Bin(0), &mut q);
    }
    f.sched.handle_message_end(p, later, &mut q);
    assert_eq!(f.sched.channels[&p].controller.in_flight(), 0);
}

#[test]
fn channels_ping_once_a_second() {
    let mut f = fixture(SwarmOptions {
        push_mode: PushMode::Hybrid,
        ..Default::default()
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let cfg = f.swarm.reader_config();
    let mut n = 0;
    for ms in (0..3000).step_by(100) {
        let (sched, swarm) = (&mut f.sched, &f.swarm);
        let at = now() + Duration::from_millis(ms);
        let msgs = written(|cw| sched.write(p, at, swarm, cw, true).unwrap(), cfg);
        n += msgs
            .iter()
            .filter(|m| matches!(m, Message::Ping(_)))
            .count();
    }
    assert_eq!(n, 3);
}

#[test]
fn pongs_reach_the_controller_and_path_samples_dont() {
    let mut f = fixture(pull());
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let msgs = written(|cw| sched.write(p, now(), swarm, cw, true).unwrap(), cfg);
    let Some(Message::Ping(ping)) = msgs.first() else {
        panic!("{msgs:?}")
    };
    f.sched
        .handle_pong(p, ping.nonce, now() + Duration::from_millis(40));
    f.sched
        .handle_path_sample(p, Duration::from_millis(70), None, now());
    assert_eq!(
        f.sched.channels[&p].controller.rtt(),
        Duration::from_millis(40)
    );
}

#[test]
fn path_samples_rank_a_seeds_holders_and_pongs_dont() {
    let mut f = adaptive_seed(4, 2);
    let mut q = MockQueue::default();
    let p = add_ready(&mut f, &mut q, 0);
    let min_rtt = |f: &mut Fixture| {
        let a = f.sched.seed_allocation(now()).unwrap();
        a.neighbours.iter().find(|n| n.peer == p).unwrap().min_rtt
    };
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let msgs = written(|cw| sched.write(p, now(), swarm, cw, true).unwrap(), cfg);
    let Some(ping) = msgs.iter().find_map(|m| match m {
        Message::Ping(x) => Some(x.nonce),
        _ => None,
    }) else {
        panic!("{msgs:?}")
    };
    f.sched
        .handle_pong(p, ping, now() + Duration::from_millis(10));
    assert_eq!(min_rtt(&mut f), None);
    f.sched
        .handle_path_sample(p, Duration::from_millis(30), None, now());
    f.sched
        .handle_path_sample(p, Duration::from_millis(20), None, now());
    assert_eq!(min_rtt(&mut f), Some(Duration::from_millis(20)));
}

/// The REQUESTs in what `p` writes at `t`.
fn requests_at(f: &mut Fixture, p: PeerKey, t: Time) -> Vec<Bin> {
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    written(
        |cw| {
            let _ = sched.write(p, t, swarm, cw, true);
        },
        cfg,
    )
    .iter()
    .filter_map(|m| match m {
        Message::Request(r) => Some(r.bin),
        _ => None,
    })
    .collect()
}

#[test]
fn requests_stay_inside_the_peers_window() {
    // Requests start inside the peer's live window even when our own next
    // missing chunk is further back. Chunks the peer evicted (its HAVE
    // history still claims them) are never answered, so a channel more
    // than a window behind that asked for them would time out on them
    // forever.
    let window = 256u64;
    let mut f = fixture(SwarmOptions {
        live_window: window as usize,
        chunks_per_signature: 16,
        ..pull()
    });
    let mut q = MockQueue::default();
    let p = f.peers[0];
    f.sched.add_channel(p, &[], now(), &mut q);
    f.sched.handle_handshake(p, window as u32);
    f.sched.s.first_chunk_set = true;
    // We read from chunk 0 and have nothing.
    f.swarm.set_offset(Bin(0));
    assert_eq!(f.swarm.store().next(), Bin(0));

    // The peer announces chunks 0..1024: it holds 768..1024.
    assert!(f.sched.handle_have(p, Bin::new(10, 0), now()));
    let requests = requests_at(&mut f, p, now());
    assert!(!requests.is_empty());
    // Nothing before its window, nor in the window's first signature unit
    // (gone by the time the request arrives).
    let lowest = requests.iter().map(|b| b.base_offset()).min().unwrap();
    assert!(lowest >= 1024 - window + 16, "{lowest}");

    // The lead grows with the stream rate: at 64 chunks a second and a 1 s
    // timeout, the oldest 64 or so chunks of the window are left alone too.
    let mut f2 = fixture(SwarmOptions {
        live_window: window as usize,
        chunks_per_signature: 16,
        ..pull()
    });
    f2.sched.add_channel(p, &[], now(), &mut q);
    f2.sched.handle_handshake(p, window as u32);
    f2.sched.s.first_chunk_set = true;
    f2.swarm.set_offset(Bin(0));
    let mut t = now();
    for i in 0..64u64 {
        t = now() + Duration::from_millis(250 * i as i64);
        assert!(f2.sched.handle_have(p, Bin::new(4, i), t));
    }
    let rate = f2.sched.s.peer_have_chunk_rate.rate(Duration::SECOND, t);
    assert!(rate >= 32, "{rate}");
    let requests = requests_at(&mut f2, p, t);
    let lowest = requests.iter().map(|b| b.base_offset()).min().unwrap();
    assert!(lowest >= 1024 - window + rate, "{lowest} {rate}");
}

#[test]
fn nodes_ask_a_shared_peer_for_different_chunks() {
    // Within a request group each node asks in its own order, so a shared
    // peer that can't serve every node sends them different chunks, which
    // they can then trade.
    let window = 1u64 << 10;
    let options = SwarmOptions {
        live_window: window as usize,
        ..pull()
    };
    let mut asked = vec![];
    for seed in [1, 2, 3] {
        let mut f = fixture(options.clone());
        f.sched = PeerSwarmScheduler::new(&f.swarm, f.sched.s.key, &mut det_rng(seed), now());
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        f.sched.s.first_chunk_set = true;
        // Two groups announced; the window allows 32 requests.
        assert!(f.sched.handle_have(p, Bin::new(7, 0), now()));
        let requests = requests_at(&mut f, p, now());
        assert_eq!(requests.len(), 32);
        // Groups in order: all from the first.
        assert!(
            requests.iter().all(|b| b.base_offset() < REQUEST_GROUP),
            "{requests:?}"
        );
        let mut set = requests.clone();
        set.sort();
        set.dedup();
        assert_eq!(set.len(), 32);
        asked.push(set);
    }
    assert_ne!(asked[0], asked[1]);
    assert_ne!(asked[1], asked[2]);

    // With room for every candidate, all are asked for.
    let mut f = fixture(options);
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.s.first_chunk_set = true;
    assert!(f.sched.handle_have(p, Bin::new(3, 0), now()));
    let mut requests = requests_at(&mut f, p, now());
    requests.sort();
    assert_eq!(requests, (0..8).map(|i| Bin(2 * i)).collect::<Vec<_>>());
}

#[test]
fn requests_take_the_oldest_groups_across_streams() {
    // A chunk's deadline follows its position, whatever its stream: a
    // round that can't take every candidate asks for the oldest group's
    // chunks of all streams before any later group's.
    let mut f = fixture(SwarmOptions {
        live_window: 1 << 10,
        stream_count: 8,
        ..pull()
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.s.first_chunk_set = true;
    // Four groups announced, 32 chunks per stream; the window allows 32
    // requests.
    assert!(f.sched.handle_have(p, Bin::new(8, 0), now()));
    let requests = requests_at(&mut f, p, now());
    assert_eq!(requests.len(), 32);
    assert!(
        requests.iter().all(|b| b.base_offset() < REQUEST_GROUP),
        "{requests:?}"
    );
    let mut streams: Vec<_> = requests.iter().map(|&b| f.sched.s.bin_stream(b)).collect();
    streams.sort();
    streams.dedup();
    assert!(streams.len() > 1, "{streams:?}");
}

#[test]
fn window_floor_carries_the_stream() {
    // After the path's latency steps up, LEDBAT reads the rise as queueing
    // until the old base delay ages out of its history (minutes) and holds
    // its window at 2 chunks per round trip, a fraction of the stream. The
    // window's floor, twice the stream's bandwidth-delay product, has to
    // carry the stream meanwhile.
    let mut f = fixture(SwarmOptions {
        live_window: 1 << 10,
        chunks_per_signature: 8,
        ..pull()
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.s.first_chunk_set = true;
    // 32 chunks a second for 20 s.
    let mut t = now();
    for i in 0..80u64 {
        t = now() + Duration::from_millis(250 * i as i64);
        assert!(f.sched.handle_have(p, Bin::new(3, i), t));
    }
    let rate = f.sched.s.peer_have_chunk_rate.rate(Duration::SECOND, t);
    assert!((24..=40).contains(&rate), "{rate}");
    {
        let l = &mut f.sched.channels[&p].controller;
        // 10 ms one way, then 150 ms: read as 140 ms of queueing.
        l.add_delay_sample(Duration::from_millis(10), 1024, t);
        l.digest_delay_samples(t);
        for _ in 0..500 {
            l.add_sent(8192, t);
            l.add_delay_sample(Duration::from_millis(150), 8192, t);
            l.digest_delay_samples(t);
        }
        assert_eq!(l.cwnd(), 2 * 1024);
        l.add_rtt_sample(Duration::from_millis(300), t);
    }
    let requests = requests_at(&mut f, p, t);
    let floor = 2 * rate as i64 * 1024 * 300 / 1000;
    let l = &f.sched.channels[&p].controller;
    assert!(l.min_cwnd() >= floor - 1024, "{} {floor}", l.min_cwnd());
    assert!(l.cwnd() >= l.min_cwnd());
    assert!(
        requests.len() as i64 >= floor / 1024 - 1,
        "{} {floor}",
        requests.len()
    );

    // Round trips past STREAM_WINDOW_FLOOR_RTT count as that.
    f.sched.channels[&p]
        .controller
        .add_rtt_sample(Duration::from_secs(600), t);
    let _ = requests_at(&mut f, p, t);
    let cap = 2 * rate as i64 * 1024 * STREAM_WINDOW_FLOOR_RTT.as_millis() / 1000;
    assert!(f.sched.channels[&p].controller.min_cwnd() <= cap);
}

#[test]
fn a_window_at_its_floor_still_asks_for_a_chunk() {
    // Twice a slow stream over a short path is less than a 4 KiB chunk,
    // and so is LEDBAT's minimum: a window held there by queueing delay
    // would ask for nothing, and never get the answer it needs to grow.
    let mut f = fixture(SwarmOptions {
        chunk_size: 4096,
        live_window: 1 << 10,
        chunks_per_signature: 8,
        ..pull()
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.s.first_chunk_set = true;
    // 8 chunks a second.
    let mut t = now();
    for i in 0..40u64 {
        t = now() + Duration::from_millis(125 * i as i64);
        assert!(f.sched.handle_have(p, Bin::new(0, i), t));
    }
    {
        let l = &mut f.sched.channels[&p].controller;
        l.add_rtt_sample(Duration::from_millis(5), t);
        l.add_delay_sample(Duration::from_millis(10), 1024, t);
        l.digest_delay_samples(t);
        for _ in 0..500 {
            l.add_sent(8192, t);
            l.add_delay_sample(Duration::from_millis(150), 8192, t);
            l.digest_delay_samples(t);
        }
        assert!(l.cwnd() < 4096, "{}", l.cwnd());
        assert_eq!(l.in_flight(), 0);
    }
    assert_eq!(requests_at(&mut f, p, t).len(), 1);
    assert_eq!(f.sched.channels[&p].controller.min_cwnd(), 4096);
}

#[test]
fn hybrid_window_floor_reads_the_minimum_round_trip() {
    for (options, on_min) in [(pull(), false), (hybrid(4), true)] {
        let mut f = fixture(SwarmOptions { ..options });
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        let l = &f.sched.channels[&p].controller;
        assert_eq!(l.floor_on_min(), on_min);
    }
}

// --- push/pull hybrid ---------------------------------------------------------

/// Hybrid at `streams` streams, a seed admitting subscribers first come
/// (the adaptive seed's tests name their policy).
fn hybrid(streams: usize) -> SwarmOptions {
    SwarmOptions {
        stream_count: streams,
        push_mode: PushMode::Hybrid,
        seed: crate::SeedPolicy::ADMISSION,
        ..Default::default()
    }
}

fn add_ready(f: &mut Fixture, q: &mut MockQueue, i: usize) -> PeerKey {
    let p = f.peers[i];
    f.sched.add_channel(p, &[i as u8 + 1], now(), q);
    f.sched.handle_handshake(p, 1 << 16);
    p
}

/// The messages `peer`'s channel writes next.
fn next_messages(f: &mut Fixture, peer: PeerKey, t: Time) -> Vec<Message<'static>> {
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    written(|cw| sched.write(peer, t, swarm, cw, true).unwrap(), cfg)
}

#[test]
fn hybrid_thicket_constraint_and_admission() {
    let mut f = fixture(hybrid(8));
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let r = add_ready(&mut f, &mut q, 1);

    // The first subscription a non-seed node accepts makes that stream its
    // interior stream.
    assert_eq!(
        f.sched
            .handle_stream_request(p, 2, Bin(0), Bin(0), now(), &mut q),
        Ok(true)
    );
    // Another stream is declined while no spare upload was measured.
    assert_eq!(
        f.sched
            .handle_stream_request(r, 5, Bin(0), Bin(0), now(), &mut q),
        Ok(true)
    );
    let st = f.sched.push_stats();
    assert_eq!((st.accepted, st.rejected, st.children), (1, 1, 1));
    assert_eq!(st.interior, Some(2));
    assert!(
        next_messages(&mut f, p, now())
            .iter()
            .any(|m| matches!(m, Message::StreamOpen(o) if o.stream == 2))
    );
    assert!(
        next_messages(&mut f, r, now())
            .iter()
            .any(|m| matches!(m, Message::StreamClose(c) if c.stream == 5))
    );

    // Once a span is stored to cost a subscriber by, pushes that fill the
    // uplink still decline it (here the node's other swarms') ...
    store_span(&mut f, now());
    f.sched.set_upload(push::UploadInfo {
        rate: 100_000,
        busy: 0.95,
        others: 100_000.0,
        ..Default::default()
    });
    f.sched
        .handle_stream_request(r, 5, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    assert_eq!(f.sched.push_stats().children, 1);
    // ... and what it writes past its pushes doesn't: answers yield to them.
    f.sched.set_upload(push::UploadInfo {
        rate: 100_000,
        busy: 0.95,
        ..Default::default()
    });
    f.sched
        .handle_stream_request(r, 5, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    let st = f.sched.push_stats();
    assert_eq!((st.accepted, st.rejected, st.children), (2, 2, 2));
    assert!(f.sched.s.streams[5].subscribers[0].extra);
    assert!(!f.sched.s.streams[2].subscribers[0].extra);

    // The seed is interior for every stream.
    let mut f = fixture(SwarmOptions {
        scheduling_method: SchedulingMethod::SEED,
        ..hybrid(8)
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    for s in 0..4 {
        f.sched
            .handle_stream_request(p, s, Bin(0), Bin(0), now(), &mut q)
            .unwrap();
    }
    let st = f.sched.push_stats();
    assert_eq!((st.accepted, st.rejected, st.interior), (4, 0, None));
}

#[test]
fn pull_load_does_not_shed_subscribers() {
    let mut f = fixture(SwarmOptions {
        scheduling_method: SchedulingMethod::SEED,
        ..hybrid(1)
    });
    let mut q = MockQueue::default();
    ready_channel(&mut f, &mut q);
    for i in 1..4 {
        add_ready(&mut f, &mut q, i);
    }
    for i in 0..4 {
        f.sched
            .handle_stream_request(f.peers[i], 0, Bin(0), Bin(0), now(), &mut q)
            .unwrap();
    }
    assert_eq!(f.sched.push_stats().children, 4);
    // About 320 chunks a second: a subscriber costs about 400 KB/s.
    let mut t = now();
    for i in 0..11 {
        t = now() + Duration::from_millis(100 + 200 * i);
        f.sched.s.push_consumed(Bin(0), 64, None, t);
    }

    // An uplink saturated by pull answers, with room for the pushes.
    f.sched.set_upload(push::UploadInfo {
        rate: 100_000_000,
        busy: 0.95,
        ..Default::default()
    });
    f.sched.run_push(t, &mut q);
    assert_eq!(f.sched.push_stats().children, 4);

    // Pushes over the interior target: enough subscribers are closed to
    // bring them under it.
    f.sched.set_upload(push::UploadInfo {
        rate: 1_390_000,
        busy: 0.95,
        ..Default::default()
    });
    f.sched.run_push(t, &mut q);
    let st = f.sched.push_stats();
    assert_eq!((st.children, st.sheds_sent), (2, 2));
}

#[test]
fn the_margin_scales_admission_and_shedding() {
    // pull_load_does_not_shed_subscribers' seed: four subscribers at about
    // 410 KB/s each, on an uplink busy `busy` of the time at 1.39 MB/s.
    let sheds = |margin: f64, busy: f64| {
        let mut f = fixture(seed_hybrid(1));
        f.sched
            .set_utilization_targets(push::UtilizationTargets::scaled(margin));
        let mut q = MockQueue::default();
        ready_channel(&mut f, &mut q);
        for i in 1..4 {
            add_ready(&mut f, &mut q, i);
        }
        for i in 0..4 {
            f.sched
                .handle_stream_request(f.peers[i], 0, Bin(0), Bin(0), now(), &mut q)
                .unwrap();
        }
        let mut t = now();
        for i in 0..11 {
            t = now() + Duration::from_millis(100 + 200 * i);
            f.sched.s.push_consumed(Bin(0), 64, None, t);
        }
        f.sched.set_upload(push::UploadInfo {
            rate: 1_390_000,
            busy,
            ..Default::default()
        });
        f.sched.run_push(t, &mut q);
        f.sched.push_stats().sheds_sent
    };
    // At margin 1 a busy time of 0.95 sheds two to bring the pushes under
    // 0.7 of the capacity, and one of 0.6 sheds none.
    assert_eq!((sheds(1.0, 0.95), sheds(1.0, 0.6)), (2, 0));
    // At 0.6 the shed target is 0.54 and the interior target 0.42: more go,
    // and a busy time of 0.6 sheds.
    assert_eq!((sheds(0.6, 0.95), sheds(0.6, 0.6)), (3, 2));
    // At 1.3 the shed target is what a saturated uplink reads at every
    // phase, 0.95 (not 1.17), which just under it doesn't reach, and the
    // interior target 0.91 keeps three of four.
    let saturated = crate::upload_meter::SATURATED_READING;
    assert_eq!((sheds(1.3, saturated), sheds(1.3, 1.0)), (1, 1));
    assert_eq!(sheds(1.3, saturated - 1e-9), 0);

    // other_swarms_pushes_count_against_admission's uplink, which reads
    // 400 KB/s, and its span, at which a subscriber costs 10,240 bytes a
    // second, and a node whose other swarms commit `others` of it: the
    // number of `stream`'s subscribers once `r` asks for it, after `p` asked
    // for stream 0. `r` is admitted while `others` and `p`'s and its own
    // cost, 20,480 bytes a second, fit under the target.
    let admits = |seed: bool, margin: f64, others: f64, stream: Stream| {
        let mut f = fixture(if seed { seed_hybrid(8) } else { hybrid(8) });
        f.sched
            .set_utilization_targets(push::UtilizationTargets::scaled(margin));
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        let r = add_ready(&mut f, &mut q, 1);
        store_span(&mut f, now());
        let upload = |others| push::UploadInfo {
            rate: 100_000,
            busy: 0.1,
            others,
            ..Default::default()
        };
        f.sched.set_upload(upload(0.0));
        f.sched
            .handle_stream_request(p, 0, Bin(0), Bin(0), now(), &mut q)
            .unwrap();
        f.sched.set_upload(upload(others));
        f.sched
            .handle_stream_request(r, stream, Bin(0), Bin(0), now(), &mut q)
            .unwrap();
        f.sched.s.streams[usize::from(stream)].subscribers.len()
    };
    // The seed's interior target: 280 KB/s at margin 1, 364 at 1.3, 168
    // at 0.6.
    assert_eq!(admits(true, 1.0, 320_000.0, 1), 0);
    assert_eq!(admits(true, 1.3, 320_000.0, 1), 1);
    assert_eq!(admits(true, 1.0, 200_000.0, 1), 1);
    assert_eq!(admits(true, 0.6, 200_000.0, 1), 0);
    // A relay's other stream, beside its interior stream 0: 200 KB/s at
    // margin 1, 260 at 1.3, 120 at 0.6.
    assert_eq!(admits(false, 1.0, 230_000.0, 1), 0);
    assert_eq!(admits(false, 1.3, 230_000.0, 1), 1);
    assert_eq!(admits(false, 1.0, 150_000.0, 1), 1);
    assert_eq!(admits(false, 0.6, 150_000.0, 1), 0);
}

#[test]
fn other_swarms_pushes_count_against_admission() {
    let mut f = fixture(seed_hybrid(4));
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let r = add_ready(&mut f, &mut q, 1);
    store_span(&mut f, now());
    // A measured uplink with room ...
    f.sched.set_upload(push::UploadInfo {
        rate: 100_000,
        busy: 0.1,
        ..Default::default()
    });
    f.sched
        .handle_stream_request(p, 0, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    assert_eq!(f.sched.push_stats().children, 1);
    // ... that the node's other swarms have committed.
    f.sched.set_upload(push::UploadInfo {
        rate: 100_000,
        busy: 0.1,
        others: 900_000.0,
        ..Default::default()
    });
    f.sched
        .handle_stream_request(r, 1, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    assert_eq!(f.sched.push_stats().children, 1);
}

#[test]
fn a_swarm_sheds_its_share_of_the_nodes_excess() {
    // Four subscribers at about 410 KB/s each on a saturated 2 MB/s
    // uplink, whose interior target is 1.4 MB/s.
    let shed = |others: f64| {
        let mut f = fixture(SwarmOptions {
            scheduling_method: SchedulingMethod::SEED,
            ..hybrid(1)
        });
        let mut q = MockQueue::default();
        ready_channel(&mut f, &mut q);
        for i in 1..4 {
            add_ready(&mut f, &mut q, i);
        }
        for i in 0..4 {
            f.sched
                .handle_stream_request(f.peers[i], 0, Bin(0), Bin(0), now(), &mut q)
                .unwrap();
        }
        let mut t = now();
        for i in 0..11 {
            t = now() + Duration::from_millis(100 + 200 * i);
            f.sched.s.push_consumed(Bin(0), 64, None, t);
        }
        f.sched.set_upload(push::UploadInfo {
            rate: 1_900_000,
            busy: 0.95,
            others,
            ..Default::default()
        });
        f.sched.run_push(t, &mut q);
        f.sched.push_stats().sheds_sent
    };
    // Alone, about 240 KB/s over: one subscriber.
    assert_eq!(shed(0.0), 1);
    // With as much again from the node's other swarms, about 1.9 MB/s
    // over, half of it this swarm's: three.
    assert_eq!(shed(1_638_400.0), 3);
}

/// Stores a munro (64 chunks of 1 KiB) a second over the
/// [`push::STORE_RATE_SPAN`] up to `at`: a span stored, at which a
/// subscriber of one of 8 streams costs 10,240 bytes a second.
fn store_span(f: &mut Fixture, at: Time) {
    let n = push::STORE_RATE_SPAN.as_secs();
    for i in (0..=n).rev() {
        f.sched
            .s
            .push_consumed(Bin(0), 64, None, at - Duration::from_secs(i));
    }
}

/// A relay of one stream in default chunks (1 KiB, 64 per munro), with
/// `peers` ready channels.
fn relay_of_one(options: SwarmOptions, peers: usize) -> (Fixture, MockQueue) {
    let key = strims_crypto::key_from_seed(&[5; 32]);
    let swarm = Swarm::new(SwarmId::new(&key.public), options).unwrap();
    let mut f = fixture_peers(swarm, peers);
    let mut q = MockQueue::default();
    ready_channel(&mut f, &mut q);
    for i in 1..peers {
        add_ready(&mut f, &mut q, i);
    }
    (f, q)
}

/// What a subscriber of a one-stream swarm costs at 64 chunks of 1 KiB every
/// 200 ms, and at 16.
const COST_AT_320: f64 = 320.0 * 1024.0 * push::PUSH_OVERHEAD;
const COST_AT_80: f64 = COST_AT_320 / 4.0;

fn assert_cost(f: &Fixture, want: f64) {
    let got = f.sched.s.stream_cost();
    assert!(
        got.is_some_and(|c| (c - want).abs() <= want * 1e-9),
        "{got:?} {want}"
    );
}

/// Requests from `peers` for stream 0 at `t` on a 2 MB/s reading, whose
/// interior target is 1.4 MB/s; the accepted, rejected and children.
fn admit_on_2mb(
    f: &mut Fixture,
    q: &mut MockQueue,
    peers: std::ops::Range<usize>,
    t: Time,
) -> (u64, u64, u64) {
    f.sched.set_upload(push::UploadInfo {
        rate: 1_900_000,
        busy: 0.95,
        ..Default::default()
    });
    for i in peers {
        f.sched
            .handle_stream_request(f.peers[i], 0, Bin(0), Bin(0), t, q)
            .unwrap();
    }
    let st = f.sched.push_stats();
    (st.accepted, st.rejected, st.children as u64)
}

#[test]
fn a_stalled_relay_costs_subscribers_the_streams_rate() {
    let (mut f, mut q) = relay_of_one(hybrid(1), 8);
    // 320 chunks a second for 10 s, then nothing for 3 s: nothing in the
    // last 2 s, and a subscriber costs the stream's 409.6 KB/s.
    for i in 0..50 {
        let t = now() + Duration::from_millis(100 + 200 * i);
        f.sched.s.push_consumed(Bin(0), 64, None, t);
    }
    let t = now() + Duration::from_millis(12_900);
    assert_eq!(f.sched.meter_facts(t, false).unwrap().stream_rate, 0.0);
    assert_cost(&f, COST_AT_320);

    // Three subscribers and no more.
    assert_eq!(admit_on_2mb(&mut f, &mut q, 0..7, t), (3, 4, 3));
    assert_eq!(f.sched.committed_push(), 3.0 * COST_AT_320);

    // The reading halves on a saturated uplink: 1.23 MB/s is 530 KB/s over
    // the 700 KB/s target, two subscribers' worth.
    f.sched.set_upload(push::UploadInfo {
        rate: 950_000,
        busy: 0.95,
        ..Default::default()
    });
    f.sched.run_push(t, &mut q);
    let st = f.sched.push_stats();
    assert_eq!((st.children, st.sheds_sent), (1, 2));
}

#[test]
fn a_subscribers_cost_follows_the_streams_rate_within_two_spans() {
    // 320 chunks a second for 10 minutes, then 80, a munro every 800 ms:
    // the spans ending at the newest span's munros read more than the new
    // rate, less as they end later, until the newest's first munro is
    // stored a span after the fall, at 4.8 s, and from then on a subscriber
    // costs the new rate, not the average since the first chunk.
    let (mut f, _) = relay_of_one(hybrid(1), 1);
    let ms = Duration::from_millis;
    let mut t = now();
    for i in 0..3000 {
        t = now() + ms(100 + 200 * i);
        f.sched.s.push_consumed(Bin(0), 64, None, t);
    }
    let fall = t;
    let mut held = COST_AT_320;
    for i in 1..=300 {
        t = fall + ms(200 * i);
        f.sched.s.push_consumed(Bin(0), 16, None, t);
        let cost = f.sched.s.stream_cost().unwrap();
        if i < 24 {
            assert!(cost > COST_AT_80 && cost <= held, "{i}: {cost}");
            held = cost;
        } else {
            assert_cost(&f, COST_AT_80);
        }
    }

    // And back up: 80 chunks a second, then 320 for 3 s: within a span.
    // The 2 s rate reads 0.9 of it 150 ms after a munro, as its window
    // holds 1.8 s.
    for i in 1..=15 {
        t += ms(200);
        f.sched.s.push_consumed(Bin(0), 64, None, t);
        if i >= 11 {
            assert_cost(&f, COST_AT_320);
        }
    }
    let t = t + ms(150);
    let raw = f.sched.meter_facts(t, false).unwrap().stream_rate;
    assert!((raw - 0.9 * COST_AT_320).abs() < 1.0, "{raw}");
    assert_cost(&f, COST_AT_320);
}

#[test]
fn a_relay_that_joins_late_admits_by_the_unmeasured_rule_until_a_span_is_stored() {
    // The relay's first chunks come 10 s on: a munro's last 8 chunks, then a
    // munro every 200 ms.
    let (mut f, mut q) = relay_of_one(hybrid(1), 8);
    let first = now() + Duration::from_secs(10);
    f.sched.s.push_consumed(Bin(0), 8, None, first);
    let mut t = first;
    for i in 1..=5 {
        t = first + Duration::from_millis(200 * i);
        f.sched.s.push_consumed(Bin(0), 64, None, t);
    }
    assert_eq!(f.sched.s.stream_cost(), None);
    assert_eq!(admit_on_2mb(&mut f, &mut q, 0..2, t), (2, 0, 2));
    // 2 s after its first whole munro, a span is stored.
    for i in 6..=11 {
        t = first + Duration::from_millis(200 * i);
        f.sched.s.push_consumed(Bin(0), 64, None, t);
        assert_eq!(f.sched.s.stream_cost().is_some(), i == 11, "{i}");
    }
    assert_cost(&f, COST_AT_320);
    assert_eq!(admit_on_2mb(&mut f, &mut q, 2..7, t), (3, 4, 3));
}

#[test]
fn a_relay_that_stalls_before_a_span_is_stored_admits_by_the_unmeasured_rule() {
    // A second of the stream, then nothing for five.
    let (mut f, mut q) = relay_of_one(hybrid(1), 8);
    for i in 0..5 {
        let t = now() + Duration::from_millis(100 + 200 * i);
        f.sched.s.push_consumed(Bin(0), 64, None, t);
    }
    let t = now() + Duration::from_secs(6);
    assert_eq!(f.sched.s.stream_cost(), None);
    let n = push::UNMEASURED_FANOUT as u64;
    assert_eq!(admit_on_2mb(&mut f, &mut q, 0..7, t), (n, 7 - n, n));
    assert_eq!(f.sched.committed_push(), 0.0);
}

#[test]
fn a_relays_bursts_cancel_over_whole_munros() {
    // Each munro's chunks come one at a time, 1 ms apart, every 200 ms,
    // and the first burst is a munro's last 40: whatever chunk came last, a
    // subscriber costs the stream's rate.
    let (mut f, _) = relay_of_one(hybrid(1), 1);
    let mut known = 0;
    for k in 0..30 {
        let from = if k == 0 { 24 } else { 0 };
        for j in from..64 {
            let t = now() + Duration::from_millis(200 * k + j);
            f.sched.s.push_consumed(Bin(0), 1, None, t);
            if f.sched.s.stream_cost().is_some() {
                assert_cost(&f, COST_AT_320);
                known += 1;
            }
        }
    }
    assert!(known > 1000, "{known}");
}

#[test]
fn munros_stored_at_once_count_each() {
    // Two munros every 400 ms, as a write of two units at once: the rate of
    // one every 200 ms.
    let (mut f, _) = relay_of_one(hybrid(1), 1);
    for i in 0..8 {
        f.sched
            .s
            .push_consumed(Bin(0), 128, None, now() + Duration::from_millis(400 * i));
    }
    assert_cost(&f, COST_AT_320);
}

#[test]
fn a_window_shorter_than_a_span_costs_by_its_munros() {
    // 512 chunks hold 8 munros, which take 1.4 s to store at 320 chunks a
    // second: the cost is known once they are.
    let (mut f, _) = relay_of_one(
        SwarmOptions {
            live_window: 512,
            ..hybrid(1)
        },
        1,
    );
    for i in 0..8 {
        assert_eq!(f.sched.s.stream_cost(), None);
        f.sched
            .s
            .push_consumed(Bin(0), 64, None, now() + Duration::from_millis(200 * i));
    }
    assert_cost(&f, COST_AT_320);
}

/// Stores a munro, 64 chunks of 1 KiB, its source signed at `signed`, at
/// `at`.
fn store_signed(f: &mut Fixture, signed: Time, at: Time) {
    f.sched
        .s
        .push_consumed(Bin(0), 64, Some((signed, signed)), at);
}

/// The source writes a munro every 200 ms from the fixture's start, each
/// reaching the relay 40 ms on, until `n` munros: the last one's signed time.
fn store_steady(f: &mut Fixture, n: i64) -> Time {
    let mut w = now();
    for i in 0..n {
        w = now() + Duration::from_millis(200 * i);
        store_signed(f, w, w + Duration::from_millis(40));
    }
    w
}

#[test]
fn a_sources_stall_leaves_subscribers_the_streams_cost() {
    // 20 s of the stream to a relay full at three children, then its source
    // writes nothing for 10 s and goes on at its rate, with nothing to catch
    // up on: the spans across the gap read low, and those before it hold the
    // cost until a span after it is stored.
    let ms = Duration::from_millis;
    let (mut f, mut q) = relay_of_one(hybrid(1), 8);
    let w = store_steady(&mut f, 100);
    assert_eq!(admit_on_2mb(&mut f, &mut q, 0..3, w + ms(40)), (3, 0, 3));
    let resume = w + Duration::from_secs(10);
    for i in 0..=15 {
        let w = resume + ms(200 * i);
        store_signed(&mut f, w, w + ms(40));
        assert_cost(&f, COST_AT_320);
        if i == 2 {
            // Four more asks are turned away.
            assert_eq!(admit_on_2mb(&mut f, &mut q, 3..7, w + ms(40)), (3, 4, 3));
            assert_eq!(f.sched.committed_push(), 3.0 * COST_AT_320);
        }
    }
}

#[test]
fn a_parents_stall_caught_up_in_a_burst_sheds_nothing() {
    // A relay of three children, as many as a 1.9 MB/s reading has room for,
    // its source's clock 10 minutes behind its own. Its parent stalls for
    // 10 s while the source writes on, then pushes the 55 munros it missed
    // in 1.1 s, and the stream on at its rate: the burst keeps the uplink
    // busy, and the cost read over the munros' written times is the
    // stream's throughout, so nothing is shed.
    let ms = Duration::from_millis;
    let skew = Duration::from_secs(600);
    let (mut f, mut q) = relay_of_one(hybrid(1), 8);
    let mut w = now();
    for i in 0..100 {
        w = now() + ms(200 * i);
        store_signed(&mut f, w - skew, w + ms(40));
    }
    assert_eq!(admit_on_2mb(&mut f, &mut q, 0..3, w + ms(40)), (3, 0, 3));
    let resume = w + ms(10_040);
    let busy = |f: &mut Fixture, q: &mut MockQueue, at: Time| {
        f.sched.set_upload(push::UploadInfo {
            rate: 1_900_000,
            busy: 0.95,
            ..Default::default()
        });
        f.sched.run_push(at, q);
        assert_cost(f, COST_AT_320);
        let st = f.sched.push_stats();
        assert_eq!((st.children, st.sheds_sent), (3, 0), "{at:?}");
    };
    for j in 1..=55 {
        let at = resume + ms(20 * j);
        store_signed(&mut f, w - skew + ms(200 * j), at);
        busy(&mut f, &mut q, at);
    }
    for j in 56..=80 {
        let w = w + ms(200 * j);
        store_signed(&mut f, w - skew, w + ms(40));
        busy(&mut f, &mut q, w + ms(40));
    }
}

#[test]
fn a_joining_relays_burst_costs_the_streams_rate() {
    // A relay joins 10 s into the stream and takes the 30 munros the source
    // wrote over the 5.8 s before in 290 ms, then the stream at its rate,
    // each munro 300 ms after it was written, by a source clock 10 minutes
    // ahead of the relay's: the cost is known once a span is written, 2 s
    // of the burst, and is the stream's from then on.
    let ms = Duration::from_millis;
    let skew = Duration::from_secs(600);
    let (mut f, _) = relay_of_one(hybrid(1), 1);
    let t0 = now() + Duration::from_secs(10);
    for j in 0..30 {
        store_signed(&mut f, t0 + skew - ms(200 * (29 - j)), t0 + ms(10 * j));
        if j < 10 {
            assert_eq!(f.sched.s.stream_cost(), None, "{j}");
        } else {
            assert_cost(&f, COST_AT_320);
        }
    }
    for k in 1..=30 {
        store_signed(&mut f, t0 + skew + ms(200 * k), t0 + ms(200 * k + 300));
        assert_cost(&f, COST_AT_320);
    }
}

#[test]
fn a_sources_times_lower_the_cost_only_by_the_lateness_banked() {
    // A source writing a munro every 200 ms by our clock but signing them
    // 400 ms apart, as at half the rate: its first spans read half, from
    // 2 s on its munros count as written when we store them, and from two
    // spans on the cost is our store rate.
    let ms = Duration::from_millis;
    let (mut f, _) = relay_of_one(hybrid(1), 1);
    let mut at = now();
    for i in 0..100 {
        at = now() + ms(200 * i);
        store_signed(&mut f, now() + ms(400 * i), at);
        if let Some(c) = f.sched.s.stream_cost() {
            assert!(c >= COST_AT_320 / 2.0 - 1e-6, "{i}: {c}");
        }
        if i >= 20 {
            assert_cost(&f, COST_AT_320);
        }
    }
    // Signed at a quarter of our clock's pace for 10 s, banking 7.5 s of
    // lateness, read at our store rate all the while; then at twice it
    // again, spending it: half the rate at most while the 7.5 s last, and
    // our store rate again a span after.
    let mut signed = now() + ms(400 * 99);
    for _ in 0..50 {
        at += ms(200);
        signed += ms(50);
        store_signed(&mut f, signed, at);
        assert_cost(&f, COST_AT_320);
    }
    let bank = at;
    for _ in 0..100 {
        at += ms(200);
        signed += ms(400);
        store_signed(&mut f, signed, at);
        let c = f.sched.s.stream_cost().unwrap();
        assert!(c >= COST_AT_320 / 2.0 - 1e-6, "{:?}: {c}", at - bank);
        if at - bank >= Duration::from_millis(9_600) {
            assert_cost(&f, COST_AT_320);
        }
    }
}

#[test]
fn a_sources_bank_is_at_most_the_span_of_the_munros_held() {
    // A window of 16 munros, 3.2 s of the stream. Signed at our clock's
    // pace for 10 s, then at a quarter of it for 30 s, falling 22.5 s
    // behind, then at twice it: the lateness banked is at most the span
    // the held munros were written over, and the cost reads our store rate
    // again within 4.6 s, half of it at the least.
    let ms = Duration::from_millis;
    let window = SwarmOptions {
        live_window: 1024,
        ..hybrid(1)
    };
    let (mut f, _) = relay_of_one(window, 1);
    let (mut at, mut signed) = (now(), now());
    for i in 0..200 {
        at = now() + ms(200 * i);
        signed += ms(if i < 50 { 200 } else { 50 });
        store_signed(&mut f, signed, at);
    }
    let bank = at;
    for _ in 0..100 {
        at += ms(200);
        signed += ms(400);
        store_signed(&mut f, signed, at);
        let c = f.sched.s.stream_cost().unwrap();
        assert!(c >= COST_AT_320 / 2.0 - 1e-6, "{:?}: {c}", at - bank);
        if at - bank >= Duration::from_millis(4_600) {
            assert_cost(&f, COST_AT_320);
        }
    }
}

#[test]
fn munros_stored_out_of_order_count_by_the_newest_signed() {
    // Each pair of munros stored the wrong way round, as pulls fill missed
    // pushes: a munro's worth more stored counts as written at the newest
    // signed time stored, and the cost is within a munro a span of the
    // stream's rate.
    let ms = Duration::from_millis;
    let (mut f, _) = relay_of_one(hybrid(1), 1);
    for j in 1..100 {
        let k = j + 1 - 2 * ((j + 1) % 2);
        store_signed(&mut f, now() + ms(200 * k), now() + ms(200 * j + 40));
        if let Some(c) = f.sched.s.stream_cost() {
            assert!(
                (c - COST_AT_320).abs() <= COST_AT_320 / 10.0 + 1e-6,
                "{j}: {c}"
            );
        }
    }
    assert!(f.sched.s.stream_cost().is_some());
}

#[test]
fn a_sources_times_never_raise_the_cost_past_the_store_rate() {
    // A source writing a munro every 200 ms by our clock but signing them
    // 50 ms apart, as at four times the rate: a span reads over its time
    // stored, and the cost, once a span is written, is our store rate.
    let (mut f, _) = relay_of_one(hybrid(1), 1);
    let mut known = None;
    for i in 0..100 {
        let at = now() + Duration::from_millis(200 * i);
        store_signed(&mut f, now() + Duration::from_millis(50 * i), at);
        if f.sched.s.stream_cost().is_some() {
            assert_cost(&f, COST_AT_320);
            known = known.or(Some(i));
        }
    }
    assert!(known.is_some_and(|i| i < 20), "{known:?}");
}

#[test]
fn a_sources_times_set_the_cost_only_over_the_first_span() {
    // A source signing its first 2 s of munros an hour apart, then at its
    // rate: its times are taken as they are until a span is stored on our
    // clock, two spans after the first chunk, and from then on the cost is
    // the stream's.
    let ms = Duration::from_millis;
    let (mut f, _) = relay_of_one(hybrid(1), 1);
    let mut signed = now();
    for i in 0..60 {
        let at = now() + ms(200 * i);
        signed += if i < 10 {
            Duration::from_secs(3600)
        } else {
            ms(200)
        };
        store_signed(&mut f, signed, at);
        let c = f.sched.s.stream_cost();
        if i < 19 {
            assert!(c.is_none_or(|c| c < COST_AT_320 / 100.0), "{i}: {c:?}");
        } else {
            assert_cost(&f, COST_AT_320);
        }
    }
}

#[test]
fn a_window_taken_at_once_costs_by_its_written_times() {
    // A window of 8 munros, as a joining relay takes it: stored at once, it
    // costs the stream's rate by the times they were written, and none
    // while those are one instant too. A window stored in one bin 10 s
    // later, the munros between signed evenly between its first's and its
    // last's time, costs the same, and so do the munros after it; one more,
    // signed at one instant, reads no span, and the cost holds.
    let window = SwarmOptions {
        live_window: 512,
        ..hybrid(1)
    };
    let (mut f, _) = relay_of_one(window.clone(), 1);
    for i in 0..8 {
        assert_eq!(f.sched.s.stream_cost(), None);
        store_signed(&mut f, now() + Duration::from_millis(200 * i), now());
    }
    assert_cost(&f, COST_AT_320);
    let at = now() + Duration::from_secs(10);
    let first = at - Duration::from_millis(1_400);
    f.sched
        .s
        .push_consumed(Bin(0), 8 * 64, Some((first, at)), at);
    assert_cost(&f, COST_AT_320);
    for i in 1..=10 {
        let w = at + Duration::from_millis(200 * i);
        store_signed(&mut f, w, w);
        assert_cost(&f, COST_AT_320);
    }
    let at = at + Duration::from_secs(10);
    f.sched.s.push_consumed(Bin(0), 8 * 64, Some((at, at)), at);
    assert_cost(&f, COST_AT_320);
    let (mut f, _) = relay_of_one(window, 1);
    for _ in 0..8 {
        store_signed(&mut f, now(), now());
    }
    assert_eq!(f.sched.s.stream_cost(), None);
}

#[test]
fn a_bin_of_signed_munros_counts_them_signed_between_its_ends() {
    // A window of 8 munros, signed 200 ms apart, stored in one bin 10 s
    // on: the store reads the signed times of the bin's first chunk and its
    // last, and the munros between count as signed evenly between them, so
    // a subscriber costs the stream's rate.
    let (mut writer, swarm) = crate::Writer::new(
        crate::WriterOptions {
            swarm_options: SwarmOptions {
                chunk_size: 1024,
                chunks_per_signature: 64,
                live_window: 512,
                ..hybrid(1)
            },
            key: strims_crypto::key_from_seed(&[5; 32]),
        },
        now(),
    )
    .unwrap();
    let mut f = fixture_with(swarm);
    let mut q = MockQueue::default();
    for i in 0..8 {
        let at = now() + Duration::from_millis(200 * i);
        writer.write(&mut f.swarm, at, &[7; 64 * 1024]).unwrap();
    }
    let at = now() + Duration::from_secs(10);
    f.sched.consume(Bin::new(9, 0), at, &f.swarm, &mut q);
    assert_cost(&f, COST_AT_320);
}

#[test]
fn a_seed_admits_by_the_unmeasured_rule_until_a_span_is_stored() {
    // A measured uplink, but nothing written yet to cost a subscriber by.
    let key = strims_crypto::key_from_seed(&[5; 32]);
    let swarm = Swarm::new(SwarmId::new(&key.public), seed_hybrid(1)).unwrap();
    let mut f = fixture_peers(swarm, 8);
    let mut q = MockQueue::default();
    ready_channel(&mut f, &mut q);
    for i in 1..8 {
        add_ready(&mut f, &mut q, i);
    }
    let n = push::UNMEASURED_FANOUT as u64;
    assert_eq!(admit_on_2mb(&mut f, &mut q, 0..7, now()), (n, 7 - n, n));
}

fn seed_hybrid(streams: usize) -> SwarmOptions {
    SwarmOptions {
        scheduling_method: SchedulingMethod::SEED,
        ..hybrid(streams)
    }
}

/// Whether `peer` subscribes to `stream`.
fn subscribed(f: &Fixture, peer: PeerKey, stream: usize) -> bool {
    f.sched.s.streams[stream]
        .subscribers
        .iter()
        .any(|x| x.channel == peer)
}

#[test]
fn a_pinned_seed_pushes_each_stream_to_its_pin() {
    let mut f = fixture(seed_hybrid(4));
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let r = add_ready(&mut f, &mut q, 1);
    f.sched
        .handle_stream_request(r, 0, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    assert!(subscribed(&f, r, 0));

    // Pinning closes the subscribers outside the pin.
    assert!(
        f.sched
            .pin_allocation(Some(vec![vec![p], vec![r], vec![], vec![]]), now(), &mut q)
    );
    assert!(!subscribed(&f, r, 0));
    assert!(
        next_messages(&mut f, r, now())
            .iter()
            .any(|m| matches!(m, Message::StreamClose(c) if c.stream == 0))
    );
    // Only the pinned peers' requests are accepted, whatever the upload.
    f.sched.set_upload(push::UploadInfo {
        rate: 100_000,
        busy: 0.1,
        ..Default::default()
    });
    for (peer, stream) in [(p, 0), (r, 0), (p, 1), (r, 1), (p, 2)] {
        f.sched
            .handle_stream_request(peer, stream, Bin(0), Bin(0), now(), &mut q)
            .unwrap();
    }
    assert!(subscribed(&f, p, 0) && subscribed(&f, r, 1));
    assert!(!subscribed(&f, r, 0) && !subscribed(&f, p, 1) && !subscribed(&f, p, 2));
    // Nothing is shed while pinned.
    f.sched.set_upload(push::UploadInfo {
        rate: 1_000,
        busy: 0.99,
        ..Default::default()
    });
    f.sched.run_push(now() + Duration::from_secs(10), &mut q);
    assert_eq!(f.sched.push_stats().children, 2);

    // Lifted, the admission decides again.
    assert!(f.sched.pin_allocation(None, now(), &mut q));
    f.sched.set_upload(push::UploadInfo {
        rate: 100_000,
        busy: 0.1,
        ..Default::default()
    });
    f.sched
        .handle_stream_request(p, 2, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    assert!(subscribed(&f, p, 2));

    // A non-seed can't be pinned.
    let mut f = fixture(hybrid(4));
    assert!(!f.sched.pin_allocation(Some(vec![vec![]; 4]), now(), &mut q));
}

fn adaptive_seed(streams: usize, peers: usize) -> Fixture {
    adaptive_seed_with(streams, peers, crate::SeedQos::ByAllocation)
}

fn adaptive_seed_with(streams: usize, peers: usize, qos: crate::SeedQos) -> Fixture {
    let key = strims_crypto::key_from_seed(&[5; 32]);
    let options = SwarmOptions {
        seed: crate::SeedPolicy {
            allocation: crate::SeedAllocation::Adaptive,
            qos,
        },
        ..seed_hybrid(streams)
    };
    fixture_peers(
        Swarm::new(SwarmId::new(&key.public), options).unwrap(),
        peers,
    )
}

/// The peers a seed's allocation holds copies at.
fn holders(f: &Fixture) -> Vec<PeerKey> {
    let a = f.sched.seed_allocation(now()).unwrap();
    a.neighbours
        .iter()
        .filter(|n| n.holder)
        .map(|n| n.peer)
        .collect()
}

/// Publishes about 320 chunks a second after `from` until `to`, so a
/// stream's subscriber costs about 400 KB/s over the stream count.
fn publish(f: &mut Fixture, from: Time, to: Time) {
    publish_chunks(f, 64, from, to);
}

/// Publishes so many chunks every 200 ms after `from` until `to`.
fn publish_chunks(f: &mut Fixture, chunks: u64, from: Time, to: Time) {
    let mut at = from;
    while at < to {
        at += Duration::from_millis(200);
        f.sched.s.push_consumed(Bin(0), chunks, None, at);
        // The neighbours announce what reaches them: none is silent.
        for c in f.sched.channels.values_mut() {
            c.quiet_since = Time::NIL;
        }
    }
}

/// A chunk pushed at `t`: one per millisecond since the fixture's start.
fn pushed_bin(t: Time) -> Bin {
    Bin(2 * (t - now()).as_millis().max(0) as u64)
}

/// A push queued at `queued` written to `p` at `at`, which `p` announces
/// once it arrived, `announce` later (never if `None`).
fn push_to(f: &mut Fixture, p: PeerKey, queued: Time, at: Time, announce: Option<Duration>) {
    let b = pushed_bin(at);
    f.sched.note_push(p, b, queued, PushFate::Written, at);
    if let Some(d) = announce {
        f.sched.handle_have(p, b, at + d);
    }
}

/// One check interval of the adaptive seed from `t`: publishing, a push
/// written to each of `pushed` after `wait` and announced, and the uplink
/// busy `busy` of the time at `rate` bytes a second.
fn alloc_check(
    f: &mut Fixture,
    q: &mut MockQueue,
    t: Time,
    pushed: &[PeerKey],
    wait: Duration,
    (rate, busy): (u64, f64),
) -> Time {
    let next = t + push::seed::ALLOC_CHECK_INTERVAL;
    publish(f, t, next);
    for &p in pushed {
        push_to(f, p, t, t + wait, Some(Duration::from_millis(20)));
    }
    // A seed that wrote what the reading shows: the growth bound doesn't
    // bind it.
    f.sched.set_upload(push::UploadInfo {
        rate,
        busy,
        reading: wrote(rate as f64 / busy.max(0.05)),
        ..Default::default()
    });
    f.sched.run_push(next, q);
    next
}

/// Six neighbours of an adaptive seed at 4 streams, with round trips of
/// 10, 20, ... 60 ms.
fn adaptive_seed_with_rtts() -> (Fixture, MockQueue, Vec<PeerKey>) {
    let mut f = adaptive_seed(4, 6);
    let mut q = MockQueue::default();
    let peers: Vec<PeerKey> = (0..6).map(|i| add_ready(&mut f, &mut q, i)).collect();
    for (i, &p) in peers.iter().enumerate() {
        let rtt = Duration::from_millis(10 * (i as i64 + 1));
        push::seed::round_trip(&mut f.sched.channels[&p].push, rtt, now());
    }
    (f, q, peers)
}

/// `p` asks the seed for stream `s` at `t`; whether it is subscribed.
fn ask(f: &mut Fixture, q: &mut MockQueue, p: PeerKey, s: u16, t: Time) -> bool {
    ask_from(f, q, p, s, Bin(0), t)
}

/// `p` asks the seed for stream `s` from `b` at `t`; whether it is
/// subscribed.
fn ask_from(f: &mut Fixture, q: &mut MockQueue, p: PeerKey, s: u16, b: Bin, t: Time) -> bool {
    f.sched
        .handle_stream_request(p, s, b, Bin(0), t, q)
        .unwrap();
    subscribed(f, p, usize::from(s))
}

/// The upload a first wave's ramp step reads: no known capacity, a rate
/// whose reading pays for every neighbour's copy, busy `busy` of the last
/// 300 ms, the links' latest excess `delay_ms`.
fn ramp_upload(f: &mut Fixture, busy: f64, delay_ms: i64) {
    f.sched.set_upload(push::UploadInfo {
        rate: 1_000_000,
        busy_recent: busy,
        push_busy_recent: busy,
        latest_delay: Some(Duration::from_millis(delay_ms)),
        ..Default::default()
    });
}

/// Whether `p` was sent a STREAM_CLOSE for `stream`.
fn declined(f: &mut Fixture, p: PeerKey, stream: u16, t: Time) -> bool {
    next_messages(f, p, t)
        .iter()
        .any(|m| matches!(m, Message::StreamClose(c) if c.stream == stream))
}

#[test]
fn without_a_known_capacity_the_first_wave_ramps_and_holds_the_rest() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    let step = push::seed::RAMP_STEP;
    publish(&mut f, now() - Duration::SECOND, now());
    // The meter reads 20 times what went out (nothing waited in the runner):
    // a reading that sizes nothing yet.
    ramp_upload(&mut f, 0.0, 0);
    for &p in &peers {
        ask(&mut f, &mut q, p, 0, now());
    }
    // Two copies, to the first two that asked; the rest wait, undeclined.
    assert_eq!(holders(&f), peers[..2].to_vec());
    for &p in &peers[2..] {
        assert!(!subscribed(&f, p, 0) && !declined(&mut f, p, 0, now()));
    }
    // The uplink keeps up: twice the copies a step later, to the next to
    // have asked.
    let mut t = now() + step;
    f.sched.run_push(t, &mut q);
    assert_eq!(holders(&f), peers[..4].to_vec());
    // A queue forms below the runner: a copy more.
    ramp_upload(&mut f, 0.0, 30);
    t += step;
    f.sched.run_push(t, &mut q);
    assert_eq!(holders(&f), peers[..5].to_vec());
    // Past the ramp's queue: it holds a step (a lone delayed echo may be a
    // retransmission), and on the second stops at half; the one still
    // waiting was declined at PENDING_MAX.
    let window = |f: &Fixture, t| f.sched.seed_allocation(t).unwrap().window;
    ramp_upload(&mut f, 0.0, 60);
    t += step;
    f.sched.run_push(t, &mut q);
    assert_eq!(window(&f, t), 5);
    t += step;
    f.sched.run_push(t, &mut q);
    assert_eq!(window(&f, t), 2);
    assert!(declined(&mut f, peers[5], 0, t));
    assert!(!subscribed(&f, peers[5], 0));
}

/// The window a ramp at five copies ends at when its links deliver
/// `copies` copies' worth (at the store rate) through a queue below the
/// runner.
fn ramp_end(copies: f64) -> usize {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    let step = push::seed::RAMP_STEP;
    publish(&mut f, now() - Duration::SECOND, now());
    ramp_upload(&mut f, 0.0, 0);
    for &p in &peers {
        ask(&mut f, &mut q, p, 0, now());
    }
    let mut t = now() + step;
    f.sched.run_push(t, &mut q);
    ramp_upload(&mut f, 0.0, 30);
    t += step;
    f.sched.run_push(t, &mut q);
    for _ in 0..push::seed::RAMP_OVER {
        t += step;
        let copy = f.sched.s.early_stream_rate(t).unwrap() * 4.0;
        f.sched.set_upload(push::UploadInfo {
            rate: 1_000_000,
            latest_delay: Some(Duration::from_millis(60)),
            delivered: copies * copy,
            ..Default::default()
        });
        f.sched.run_push(t, &mut q);
    }
    f.sched.seed_allocation(t).unwrap().window
}

#[test]
fn the_ramp_ends_at_the_copies_its_links_delivered() {
    // Between half and one fewer: an uplink that carried four and a half
    // of the five copies keeps four, one that carried them all keeps four
    // too (the queue showed it overshot), and one that carried one goes to
    // half.
    assert_eq!(ramp_end(4.5), 4);
    assert_eq!(ramp_end(9.0), 4);
    assert_eq!(ramp_end(1.0), 2);
}

/// The tap gives each step of the first wave's ramp that grew it, and its
/// end, a budget row of the copies they left, by their cause: with the store
/// rate since the first chunk, and no store rate or budget reading, which an
/// unmeasured ramp doesn't read.
#[test]
fn the_tap_gives_the_ramps_copies() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    f.sched.s.tap.set(true);
    let step = push::seed::RAMP_STEP;
    publish(&mut f, now() - Duration::SECOND, now());
    ramp_upload(&mut f, 0.0, 0);
    for &p in &peers {
        ask(&mut f, &mut q, p, 0, now());
    }
    // Doubled, a copy more, held, then ended at half.
    let mut t = now();
    for delay in [0, 30, 60, 60] {
        ramp_upload(&mut f, 0.0, delay);
        t += step;
        f.sched.run_push(t, &mut q);
    }
    let rows: Vec<_> = tapped(&mut f)
        .into_iter()
        .filter_map(|e| match e.kind {
            TapKind::SeedBudget {
                cause,
                copies,
                budget_capacity: None,
                stream_rate: None,
                early_rate: Some(r),
                ..
            } if cause != crate::BudgetCause::Check && r > 0 => Some((cause, copies)),
            TapKind::SeedBudget { cause, .. } if cause != crate::BudgetCause::Check => {
                panic!("{e:?}")
            }
            _ => None,
        })
        .collect();
    use crate::BudgetCause::{Ramp, RampEnd};
    assert_eq!(rows, vec![(Ramp, 4), (Ramp, 5), (RampEnd, 2)]);
}

#[test]
fn the_ramp_grows_only_while_its_copies_are_held() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    let step = push::seed::RAMP_STEP;
    let window = |f: &Fixture, t| f.sched.seed_allocation(t).unwrap().window;
    publish(&mut f, now() - Duration::SECOND, now());
    ramp_upload(&mut f, 0.0, 0);
    for &p in &peers[..2] {
        ask(&mut f, &mut q, p, 0, now());
    }
    // Both copies held: it doubles. Then two of four are held, and it
    // holds however idle the uplink, until the rest ask.
    let mut t = now() + step;
    f.sched.run_push(t, &mut q);
    assert_eq!(window(&f, t), 4);
    t += step;
    f.sched.run_push(t, &mut q);
    assert_eq!(window(&f, t), 4);
    for &p in &peers[2..] {
        ask(&mut f, &mut q, p, 0, t);
    }
    assert_eq!(holders(&f), peers[..4].to_vec());
    t += step;
    f.sched.run_push(t, &mut q);
    assert_eq!(holders(&f), peers.to_vec());
}

#[test]
fn the_ramp_stops_at_the_copies_the_reading_pays_for() {
    // The busy-time reading pays for three copies (150 KB/s at no busy
    // time reads 3 MB/s): with no queue to stop it, the ramp stops there
    // rather than doubling to four.
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    let step = push::seed::RAMP_STEP;
    let window = |f: &Fixture, t| f.sched.seed_allocation(t).unwrap().window;
    publish(&mut f, now() - Duration::SECOND, now());
    f.sched.set_upload(push::UploadInfo {
        rate: 150_000,
        latest_delay: Some(Duration::ZERO),
        ..Default::default()
    });
    for &p in &peers {
        ask(&mut f, &mut q, p, 0, now());
    }
    let mut t = now();
    for _ in 0..4 {
        publish(&mut f, t, t + step);
        t += step;
        f.sched.run_push(t, &mut q);
    }
    assert_eq!(window(&f, t), 3);
}

#[test]
fn a_held_request_is_declined_inside_the_childs_open_timeout() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    publish(&mut f, now() - Duration::SECOND, now());
    ramp_upload(&mut f, 0.0, 30);
    for &p in &peers {
        ask(&mut f, &mut q, p, 0, now());
    }
    // A copy more per step, as a queue forms; at PENDING_MAX the requests
    // the copies didn't reach are declined, before the child gives up.
    let t = now() + push::seed::PENDING_MAX;
    assert!(t < now() + push::OPEN_TIMEOUT);
    f.sched.run_push(t, &mut q);
    assert_eq!(holders(&f), peers[..3].to_vec());
    for &p in &peers[3..] {
        assert!(declined(&mut f, p, 0, t));
    }
}

#[test]
fn a_known_capacity_sizes_the_first_wave_at_once() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    publish(&mut f, now() - Duration::SECOND, now());
    f.sched.set_upload(push::UploadInfo {
        rate: 100_000,
        hint: Some(10_000_000),
        ..Default::default()
    });
    for &p in &peers {
        ask(&mut f, &mut q, p, 0, now());
    }
    assert_eq!(holders(&f), peers.to_vec());
}

#[test]
fn an_adaptive_seed_pushes_whole_copies_to_its_nearest() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    // With nothing measured the window is one copy: the first to ask
    // holds it, here the farthest.
    for &p in peers.iter().rev() {
        ask(&mut f, &mut q, p, 0, now());
    }
    assert_eq!(holders(&f), vec![peers[5]]);
    // A holder may take every stream; anyone else none.
    assert!(ask(&mut f, &mut q, peers[5], 1, now()));
    assert!(!ask(&mut f, &mut q, peers[0], 1, now()));

    // Its pushes keep up: the window doubles at each check while it leads
    // the copies in use at most twice, up to what the uplink pays for at
    // the store rate so far, and the free copies go to the nearest that
    // asked.
    let ms = Duration::from_millis;
    let t = alloc_check(&mut f, &mut q, now(), &[peers[5]], ms(5), (1_200_000, 0.5));
    assert_eq!(holders(&f), vec![peers[0], peers[5]]);
    let t = alloc_check(&mut f, &mut q, t, &[peers[5]], ms(5), (1_200_000, 0.5));
    assert_eq!(holders(&f), vec![peers[0], peers[5]]);
    assert!(ask(&mut f, &mut q, peers[0], 0, t));
    let mut t = alloc_check(&mut f, &mut q, t, &[peers[5]], ms(5), (1_200_000, 0.5));
    assert_eq!(holders(&f), vec![peers[0], peers[1], peers[5]]);
    t = alloc_check(&mut f, &mut q, t, &[peers[5]], ms(5), (1_200_000, 0.5));
    assert_eq!(holders(&f), vec![peers[0], peers[1], peers[2], peers[5]]);
    for &p in &peers[1..3] {
        assert!(ask(&mut f, &mut q, p, 0, t));
    }
    assert!(!ask(&mut f, &mut q, peers[3], 0, t));

    // Once measured, a budget of two copies (8 subscribers at about
    // 100 KB/s, at 70 % of the capacity): the farthest go, losing their
    // subscriptions.
    t = alloc_check(&mut f, &mut q, t, &[peers[0]], ms(5), (1_200_000, 1.0));
    assert_eq!(holders(&f), peers[..2].to_vec());
    assert!(!subscribed(&f, peers[5], 0) && !subscribed(&f, peers[5], 1));
    assert!(ask(&mut f, &mut q, peers[1], 2, t));

    // A holder that gives up every subscription gives its copy back once
    // the grace since it last asked has passed.
    for s in [0, 2] {
        f.sched.handle_stream_cancel(peers[1], s, t).unwrap();
    }
    t = alloc_check(&mut f, &mut q, t, &[peers[0]], ms(5), (1_200_000, 1.0));
    assert_eq!(holders(&f), peers[..2].to_vec());
    let asked = t - push::seed::ALLOC_CHECK_INTERVAL;
    while t <= asked + push::seed::HOLDER_GRACE {
        t = alloc_check(&mut f, &mut q, t, &[peers[0]], ms(5), (1_200_000, 1.0));
    }
    assert_eq!(holders(&f), vec![peers[0]]);
    assert!(ask(&mut f, &mut q, peers[2], 0, t));

    // With room for everyone's every stream, the window grows into it, and
    // then everyone is accepted.
    for _ in 0..3 {
        t = alloc_check(&mut f, &mut q, t, &[peers[0]], ms(5), (100_000_000, 0.5));
    }
    assert!(ask(&mut f, &mut q, peers[4], 3, t));
}

#[test]
fn a_holder_whose_link_stands_a_queue_spills_its_streams() {
    for uplink in [false, true] {
        a_holder_spills(uplink);
    }
}

/// What `a_holder_whose_link_stands_a_queue_spills_its_streams` tests, the
/// uplink's queue read by the busy time's meter, or by the `uplink` meter.
fn a_holder_spills(uplink: bool) {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    let ms = Duration::from_millis;
    for s in 0..4 {
        assert!(ask(&mut f, &mut q, peers[0], s, now()));
    }
    // A check at which peers[0]'s link stood 300 ms of queue, on an uplink
    // with no queue of its own (or with one: `draining`).
    let check = |f: &mut Fixture, q: &mut MockQueue, t: Time, draining: bool| -> Time {
        let next = t + push::seed::ALLOC_CHECK_INTERVAL;
        publish(f, t, next);
        push_to(f, peers[0], t, t + ms(5), Some(ms(20)));
        push::seed::round_trip(&mut f.sched.channels[&peers[0]].push, ms(310), t + ms(500));
        // One copy's budget (600 KB/s at 70 % pays for four subscribers at
        // about 100 KB/s).
        f.sched.set_upload(push::UploadInfo {
            rate: 600_000,
            busy: 1.0,
            reading: match uplink {
                true => CapacityReading::Uplink(UplinkReading {
                    capacity: Some(600_000.0),
                    queue: draining,
                    shown: draining,
                }),
                false => CapacityReading::Busy(BusyReading {
                    draining,
                    drained: Some(600_000.0),
                    ..Default::default()
                }),
            },
            ..Default::default()
        });
        f.sched.run_push(next, q);
        next
    };
    let streams = |f: &Fixture, p: PeerKey| (0..4).filter(|&s| subscribed(f, p, s)).count();
    // A full uplink is no slow link: nothing spills, so no one else takes a
    // stream of its copy.
    let mut t = now();
    for _ in 0..3 {
        t = check(&mut f, &mut q, t, true);
    }
    assert_eq!(streams(&f, peers[0]), 4);
    assert!(!ask(&mut f, &mut q, peers[1], 3, t));
    // An uplink with room: after two checks behind, half its streams spill,
    // and it keeps them until a satellite took them.
    for _ in 0..2 {
        t = check(&mut f, &mut q, t, false);
    }
    assert_eq!(streams(&f, peers[0]), 4);
    assert!(!ask(&mut f, &mut q, peers[1], 0, t));
    assert!(!ask(&mut f, &mut q, peers[2], 0, t));
    assert!(ask(&mut f, &mut q, peers[1], 3, t));
    // A satellite holds as few of the seed's streams as any neighbour that
    // asked lately: one each here.
    assert!(!ask(&mut f, &mut q, peers[1], 2, t));
    assert!(ask(&mut f, &mut q, peers[2], 2, t));
    t = check(&mut f, &mut q, t, false);
    assert!(!subscribed(&f, peers[0], 3) && !subscribed(&f, peers[0], 2));
    assert!(subscribed(&f, peers[1], 3) && subscribed(&f, peers[2], 2));
    assert_eq!(holders(&f), peers[..3].to_vec());
    // Still behind: it spills again, down to one.
    t = check(&mut f, &mut q, t, false);
    assert!(ask(&mut f, &mut q, peers[3], 1, t));
    check(&mut f, &mut q, t, false);
    assert_eq!(streams(&f, peers[0]), 1);
}

#[test]
fn a_stream_its_holder_cancels_goes_to_a_near_satellite_until_it_asks_again() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    let ms = Duration::from_millis;
    // One copy, held by peers[1] (20 ms).
    for s in 0..4 {
        assert!(ask(&mut f, &mut q, peers[1], s, now()));
    }
    let one_copy = (600_000, 1.0);
    let mut t = alloc_check(&mut f, &mut q, now(), &[peers[1]], ms(5), one_copy);
    assert_eq!(holders(&f), vec![peers[1]]);
    // It cancels stream 3 and keeps its copy: no one else takes stream 3
    // from the seed, so a neighbour no farther than the holder may hold it
    // as a satellite, and one farther may not.
    f.sched.handle_stream_cancel(peers[1], 3, t).unwrap();
    assert!(!ask(&mut f, &mut q, peers[5], 3, t));
    f.sched.s.tap.set(true);
    assert!(ask(&mut f, &mut q, peers[0], 3, t));
    // The tap gives its join as a satellite's.
    let joined: Vec<_> = tapped(&mut f)
        .into_iter()
        .filter(|e| matches!(e.kind, TapKind::HolderJoined { .. }))
        .map(|e| (e.peer, e.kind))
        .collect();
    assert_eq!(
        joined,
        vec![(Some(peers[0]), TapKind::HolderJoined { satellite: true })]
    );
    t = alloc_check(&mut f, &mut q, t, &[peers[1]], ms(5), one_copy);
    assert!(subscribed(&f, peers[0], 3));
    assert_eq!(holders(&f), vec![peers[0], peers[1]]);
    // The holder asks for it again and takes it back.
    assert!(ask(&mut f, &mut q, peers[1], 3, t));
    alloc_check(&mut f, &mut q, t, &[peers[1]], ms(5), one_copy);
    assert!(subscribed(&f, peers[1], 3));
    assert!(!subscribed(&f, peers[0], 3));
}

#[test]
fn a_nearer_neighbour_takes_a_copy_once_it_subscribed() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    let ms = Duration::from_millis;
    let saturated = (300_000, 1.0);
    assert!(ask(&mut f, &mut q, peers[5], 0, now()));
    assert!(!ask(&mut f, &mut q, peers[0], 0, now()));
    assert!(!ask(&mut f, &mut q, peers[4], 0, now()));
    // The nearest that asked is given the copy, and the farthest keeps it
    // until the new holder subscribes ...
    let mut t = alloc_check(&mut f, &mut q, now(), &[peers[5]], ms(5), saturated);
    assert_eq!(holders(&f), vec![peers[0], peers[5]]);
    assert!(subscribed(&f, peers[5], 0));
    assert!(!ask(&mut f, &mut q, peers[4], 0, t));
    assert!(ask(&mut f, &mut q, peers[0], 0, t));
    t = alloc_check(&mut f, &mut q, t, &[peers[5]], ms(5), saturated);
    assert_eq!(holders(&f), vec![peers[0]]);
    assert!(!subscribed(&f, peers[5], 0));
    // ... and a holder left without a subscription gives it back after the
    // grace, for the next to ask.
    f.sched.handle_stream_cancel(peers[0], 0, t).unwrap();
    let asked = t - push::seed::ALLOC_CHECK_INTERVAL;
    while t <= asked + push::seed::HOLDER_GRACE {
        t = alloc_check(&mut f, &mut q, t, &[], ms(5), saturated);
    }
    assert!(holders(&f).is_empty());
    assert!(ask(&mut f, &mut q, peers[3], 0, t));
}

#[test]
fn an_adaptive_seeds_window_follows_its_pushes() {
    let mut f = adaptive_seed(4, 3);
    let mut q = MockQueue::default();
    let peers: Vec<PeerKey> = (0..3).map(|i| add_ready(&mut f, &mut q, i)).collect();
    for (i, &p) in peers.iter().enumerate() {
        let rtt = Duration::from_millis(10 * (i as i64 + 1));
        push::seed::round_trip(&mut f.sched.channels[&p].push, rtt, now());
    }
    for &p in &peers[..2] {
        ask(&mut f, &mut q, p, 0, now());
    }
    assert_eq!(holders(&f), vec![peers[0]]);
    let window = |f: &Fixture| f.sched.seed_allocation(now()).unwrap().window;
    let ms = Duration::from_millis;
    // A budget of three copies once measured.
    let saturated = (2_000_000, 1.0);

    // No pushes, no evidence.
    let mut t = alloc_check(&mut f, &mut q, now(), &[], ms(0), saturated);
    assert_eq!(window(&f), 1);
    // Pushes that keep up on a saturated uplink: the window leads the
    // copies in use twice at most, and the free copy goes to the one that
    // asked.
    t = alloc_check(&mut f, &mut q, t, &[peers[0]], ms(20), saturated);
    assert_eq!(window(&f), 2);
    assert_eq!(holders(&f), peers[..2].to_vec());
    t = alloc_check(&mut f, &mut q, t, &[peers[0]], ms(20), saturated);
    assert_eq!(window(&f), 2);
    assert!(ask(&mut f, &mut q, peers[1], 0, t));
    // The second copy in use is a check old before the window grows on it.
    t = alloc_check(&mut f, &mut q, t, &peers[..2], ms(20), saturated);
    assert_eq!(window(&f), 2);
    // Pushes queued before the window changed don't count. Queues that
    // don't empty hold it; queues near going stale at both holders halve
    // it, and the farther goes.
    push_to(&mut f, peers[1], t - ms(1500), t, Some(ms(20)));
    t = alloc_check(&mut f, &mut q, t, &peers[..2], ms(20), saturated);
    assert_eq!(window(&f), 3);
    t = alloc_check(&mut f, &mut q, t, &peers[..2], ms(300), saturated);
    assert_eq!(window(&f), 3);
    t = alloc_check(&mut f, &mut q, t, &peers[..2], ms(600), saturated);
    assert_eq!(window(&f), 1);
    assert_eq!(holders(&f), vec![peers[0]]);
    assert!(!subscribed(&f, peers[1], 0));
    // A stale drop overloads: on an uplink with idle time it neither cuts
    // the window nor lets it grow.
    f.sched
        .note_push(peers[0], pushed_bin(t), t, PushFate::Stale, t + ms(1100));
    t = alloc_check(&mut f, &mut q, t, &[], ms(0), (2_000_000, 0.5));
    assert_eq!(window(&f), 1);
    alloc_check(&mut f, &mut q, t, &[peers[0]], ms(5), (2_000_000, 0.5));
    assert_eq!(window(&f), 2);
}

#[test]
fn an_adaptive_seed_bars_a_holder_that_doesnt_announce_its_pushes() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    let ms = Duration::from_millis;
    // Each interval peers[0] announces its push 800 ms after it arrived,
    // peers[1] never.
    let check = |f: &mut Fixture, q: &mut MockQueue, t: Time| -> Time {
        let next = t + push::seed::ALLOC_CHECK_INTERVAL;
        publish(f, t, next);
        push_to(f, peers[0], t, t + ms(5), Some(ms(800)));
        if subscribed(f, peers[1], 0) {
            push_to(f, peers[1], t, t + ms(5), None);
        }
        f.sched.set_upload(push::UploadInfo {
            rate: 2_000_000,
            busy: 1.0,
            ..Default::default()
        });
        f.sched.run_push(next, q);
        next
    };
    let neighbour = |f: &Fixture, p: PeerKey, t: Time| {
        let a = f.sched.seed_allocation(t).unwrap();
        a.neighbours.into_iter().find(|n| n.peer == p).unwrap()
    };
    let mut t = now();
    assert!(ask(&mut f, &mut q, peers[0], 0, t));
    assert!(!ask(&mut f, &mut q, peers[1], 0, t));
    // A check in use later the window doubles, and the free copy goes to
    // the one that asked.
    t = check(&mut f, &mut q, t);
    t = check(&mut f, &mut q, t);
    assert_eq!(holders(&f), peers[..2].to_vec());
    assert!(ask(&mut f, &mut q, peers[1], 0, t));
    // A push is due at the check after next; three due in a row
    // unannounced take its copy and bar it.
    for _ in 0..3 {
        t = check(&mut f, &mut q, t);
        assert_eq!(holders(&f), peers[..2].to_vec());
    }
    t = check(&mut f, &mut q, t);
    assert_eq!(holders(&f), vec![peers[0]]);
    assert!(!subscribed(&f, peers[1], 0));
    assert!(neighbour(&f, peers[1], t).barred);
    assert_eq!(f.sched.seed_allocation(t).unwrap().counters.silenced, 1);
    // While barred it is declined, and it is no asker for a free copy.
    let barred = t;
    while t < barred + push::seed::HOLDER_BAR - ms(1) {
        assert!(!ask(&mut f, &mut q, peers[1], 0, t));
        t = check(&mut f, &mut q, t);
        assert_eq!(holders(&f), vec![peers[0]]);
    }
    // Then it may hold again; barred a second time, for twice as long.
    t = check(&mut f, &mut q, t);
    assert!(!neighbour(&f, peers[1], t).barred);
    assert!(ask(&mut f, &mut q, peers[1], 0, t));
    assert_eq!(holders(&f), peers[..2].to_vec());
    while holders(&f).len() == 2 {
        t = check(&mut f, &mut q, t);
    }
    let barred = t;
    assert!(neighbour(&f, peers[1], barred + push::seed::HOLDER_BAR * 2 - ms(1)).barred);
    assert!(!neighbour(&f, peers[1], barred + push::seed::HOLDER_BAR * 2).barred);
    assert_eq!(f.sched.seed_allocation(t).unwrap().counters.silenced, 2);
}

#[test]
fn an_adaptive_seed_times_cancelled_pushes() {
    // A push its holder cancelled waited in the seed's queue all the same,
    // so its wait drives the window; the holder never got it, so it isn't
    // due to announce it.
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    let ms = Duration::from_millis;
    let cancelled = |f: &mut Fixture, p: PeerKey, t: Time, wait: Duration| {
        f.sched
            .note_push(p, pushed_bin(t + wait), t, PushFate::Cancelled, t + wait);
    };
    // Each interval peers[0] is pushed to and announces it; peers[1]
    // cancels every push.
    let check = |f: &mut Fixture, q: &mut MockQueue, t: Time| -> Time {
        let next = t + push::seed::ALLOC_CHECK_INTERVAL;
        publish(f, t, next);
        push_to(f, peers[0], t, t + ms(5), Some(ms(20)));
        if subscribed(f, peers[1], 0) {
            cancelled(f, peers[1], t, ms(5));
        }
        f.sched.set_upload(push::UploadInfo {
            rate: 2_000_000,
            busy: 1.0,
            ..Default::default()
        });
        f.sched.run_push(next, q);
        next
    };
    let mut t = now();
    assert!(ask(&mut f, &mut q, peers[0], 0, t));
    assert!(!ask(&mut f, &mut q, peers[1], 0, t));
    t = check(&mut f, &mut q, t);
    assert!(ask(&mut f, &mut q, peers[1], 0, t));
    // Past the checks that bar a silent holder, it still holds.
    for _ in 0..push::seed::SILENT_CHECKS + 2 {
        t = check(&mut f, &mut q, t);
        assert_eq!(holders(&f), peers[..2].to_vec());
    }
    assert_eq!(f.sched.seed_allocation(t).unwrap().counters.silenced, 0);

    // Cancelled pushes alone, 600 ms in the queue of a saturated uplink,
    // halve the window.
    let window = |f: &Fixture| f.sched.seed_allocation(now()).unwrap().window;
    let before = window(&f);
    assert!(before >= 2, "{before}");
    let next = t + push::seed::ALLOC_CHECK_INTERVAL;
    publish(&mut f, t, next);
    cancelled(&mut f, peers[1], t, ms(600));
    f.sched.set_upload(push::UploadInfo {
        rate: 2_000_000,
        busy: 1.0,
        ..Default::default()
    });
    f.sched.run_push(next, &mut q);
    assert_eq!(window(&f), before / 2);
}

#[test]
fn an_adaptive_seeds_first_wave_takes_what_its_uplink_pays_for() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    // Publishing for a second on an uplink measured at 2 MB/s: two copies
    // at 70 %, at the store rate since the first chunk.
    publish(&mut f, now(), now() + Duration::SECOND);
    let t = now() + Duration::SECOND;
    f.sched.set_upload(push::UploadInfo {
        rate: 2_000_000,
        busy: 1.0,
        ..Default::default()
    });
    for &p in &peers {
        ask(&mut f, &mut q, p, 0, t);
    }
    assert_eq!(holders(&f), peers[..2].to_vec());
}

#[test]
fn an_adaptive_seeds_first_wave_leaves_room_for_other_swarms() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    // The uplink of the test above, half of whose 70 % the node's other
    // swarms have committed: one copy.
    publish(&mut f, now(), now() + Duration::SECOND);
    let t = now() + Duration::SECOND;
    f.sched.set_upload(push::UploadInfo {
        rate: 2_000_000,
        busy: 1.0,
        others: 700_000.0,
        ..Default::default()
    });
    for &p in &peers {
        ask(&mut f, &mut q, p, 0, t);
    }
    assert_eq!(holders(&f), peers[..1].to_vec());
}

#[test]
fn without_uplink_shares_an_adaptive_seeds_window_is_its_budget() {
    let mut f = adaptive_seed_with(4, 3, crate::SeedQos::Equal);
    let mut q = MockQueue::default();
    let peers: Vec<PeerKey> = (0..3).map(|i| add_ready(&mut f, &mut q, i)).collect();
    let window = |f: &Fixture| f.sched.seed_allocation(now()).unwrap().window;
    ask(&mut f, &mut q, peers[0], 0, now());
    // Overloaded pushes on a saturated uplink cut nothing: the window is
    // what the uplink pays for (three copies at 2 MB/s once measured).
    let ms = Duration::from_millis;
    let mut t = now();
    for _ in 0..4 {
        t = alloc_check(&mut f, &mut q, t, &[peers[0]], ms(600), (2_000_000, 1.0));
    }
    assert_eq!(window(&f), 3);
}

#[test]
fn under_one_copy_a_holder_keeps_every_stream() {
    let mut f = adaptive_seed(4, 2);
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    for s in 0..4 {
        f.sched
            .handle_stream_request(p, s, Bin(0), Bin(0), now(), &mut q)
            .unwrap();
    }
    // Two subscribers' worth: the budget is one copy.
    let t = now() + Duration::from_secs(1);
    publish(&mut f, now(), t);
    f.sched.set_upload(push::UploadInfo {
        rate: 300_000,
        busy: 1.0,
        ..Default::default()
    });
    f.sched.run_push(t, &mut q);
    publish(&mut f, t, t + push::seed::ALLOC_MEASURE);
    let t = t + push::seed::ALLOC_MEASURE;
    f.sched.run_push(t, &mut q);
    assert_eq!(f.sched.push_stats().children, 4);
    assert_eq!(f.sched.seed_allocation(t).unwrap().budget, 4);
    assert_eq!(holders(&f), vec![p]);
}

#[test]
fn the_budget_leaves_out_the_time_data_waited_only_for_links_that_hold_it_back() {
    let budget = |budget_busy| {
        let mut f = adaptive_seed(4, 2);
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        for s in 0..4 {
            f.sched
                .handle_stream_request(p, s, Bin(0), Bin(0), now(), &mut q)
                .unwrap();
        }
        let t = now() + Duration::from_secs(1);
        publish(&mut f, now(), t);
        f.sched.set_upload(push::UploadInfo {
            rate: 900_000,
            busy: 1.0,
            budget_busy,
            reading: wrote(1_800_000.0),
            ..Default::default()
        });
        f.sched.run_push(t, &mut q);
        publish(&mut f, t, t + push::seed::ALLOC_MEASURE);
        let t = t + push::seed::ALLOC_MEASURE;
        f.sched.run_push(t, &mut q);
        f.sched.seed_allocation(t).unwrap().budget
    };
    // Busy all the time, half of it with data only for links that hold it
    // back: the budget pays for twice what the whole busy time would.
    assert_eq!(budget(None), 6);
    assert_eq!(budget(Some(0.5)), 12);
}

/// An adaptive seed spends its margin's share of the capacity wherever it
/// sizes copies by a reading: its first wave, its ramp's steps, the window's
/// cap before the budget is measured, and the measured budget. Each at
/// margins 0.6, 1 and 1.3 (a share of 0.42, 0.7 and 0.91), on the tests'
/// readings above.
#[test]
fn the_margin_scales_what_a_seeds_reading_pays_for() {
    let ms = Duration::from_millis;
    let margined = |margin: f64| {
        let (mut f, q, peers) = adaptive_seed_with_rtts();
        f.sched
            .set_utilization_targets(push::UtilizationTargets::scaled(margin));
        (f, q, peers)
    };
    // an_adaptive_seeds_first_wave_takes_what_its_uplink_pays_for: two
    // copies of 2 MB/s at 0.7.
    let first_wave = |margin| {
        let (mut f, mut q, peers) = margined(margin);
        publish(&mut f, now(), now() + Duration::SECOND);
        let t = now() + Duration::SECOND;
        f.sched.set_upload(push::UploadInfo {
            rate: 2_000_000,
            busy: 1.0,
            ..Default::default()
        });
        for &p in &peers {
            ask(&mut f, &mut q, p, 0, t);
        }
        holders(&f).len()
    };
    assert_eq!([0.6, 1.0, 1.3].map(first_wave), [1, 2, 3]);

    // the_ramp_stops_at_the_copies_the_reading_pays_for: three at 0.7.
    let ramp = |margin| {
        let (mut f, mut q, peers) = margined(margin);
        let step = push::seed::RAMP_STEP;
        publish(&mut f, now() - Duration::SECOND, now());
        f.sched.set_upload(push::UploadInfo {
            rate: 150_000,
            latest_delay: Some(Duration::ZERO),
            ..Default::default()
        });
        for &p in &peers {
            ask(&mut f, &mut q, p, 0, now());
        }
        let mut t = now();
        for _ in 0..4 {
            publish(&mut f, t, t + step);
            t += step;
            f.sched.run_push(t, &mut q);
        }
        f.sched.seed_allocation(t).unwrap().window
    };
    // At 0.6 it pays for one, under the ramp's first two.
    assert_eq!([0.6, 1.0, 1.3].map(ramp), [2, 3, 4]);

    // Checks before the budget is measured, the holders' pushes keeping up
    // on an uplink read at 1.2 MB/s: the window doubles a copy in use a
    // check old, up to what the reading pays for, one copy at 0.7.
    let unmeasured = |margin| {
        let (mut f, mut q, peers) = margined(margin);
        for &p in &peers {
            ask(&mut f, &mut q, p, 0, now());
        }
        let mut t = now();
        for _ in 0..2 {
            let held = holders(&f);
            t = alloc_check(&mut f, &mut q, t, &held, ms(5), (600_000, 0.5));
        }
        let a = f.sched.seed_allocation(t).unwrap();
        assert_eq!(a.budget, 0, "{margin}: measured");
        a.window
    };
    assert_eq!([0.6, 1.0, 1.3].map(unmeasured), [1, 1, 2]);

    // the_budget_leaves_out_the_time_data_waited_only_for_links_that_hold_it_back:
    // six stream slots at 0.7.
    let budget = |margin| {
        let mut f = adaptive_seed(4, 2);
        f.sched
            .set_utilization_targets(push::UtilizationTargets::scaled(margin));
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        for s in 0..4 {
            f.sched
                .handle_stream_request(p, s, Bin(0), Bin(0), now(), &mut q)
                .unwrap();
        }
        let t = now() + Duration::from_secs(1);
        publish(&mut f, now(), t);
        f.sched.set_upload(push::UploadInfo {
            rate: 900_000,
            busy: 1.0,
            reading: wrote(1_800_000.0),
            ..Default::default()
        });
        f.sched.run_push(t, &mut q);
        publish(&mut f, t, t + push::seed::ALLOC_MEASURE);
        let t = t + push::seed::ALLOC_MEASURE;
        f.sched.run_push(t, &mut q);
        f.sched.seed_allocation(t).unwrap().budget
    };
    assert_eq!([0.6, 1.0, 1.3].map(budget), [4, 6, 7]);
}

/// The window's check reads the uplink as saturated from the shed target
/// on: an_adaptive_seeds_window_follows_its_pushes' seed at a window of
/// three, whose holders' pushes then wait near going stale on an uplink busy
/// 0.6 of the time, holds it under the shed target of margin 1 (0.9), and
/// halves it at margin 0.6's (0.54); and at margin 1.3's, it halves it on
/// an uplink busy throughout, as it reads at the phase that shows least.
#[test]
fn the_window_reads_a_saturated_uplink_at_the_shed_target() {
    let window = |shed: f64, busy: f64| {
        let mut f = adaptive_seed(4, 3);
        let mut q = MockQueue::default();
        let peers: Vec<PeerKey> = (0..3).map(|i| add_ready(&mut f, &mut q, i)).collect();
        for (i, &p) in peers.iter().enumerate() {
            let rtt = Duration::from_millis(10 * (i as i64 + 1));
            push::seed::round_trip(&mut f.sched.channels[&p].push, rtt, now());
        }
        for &p in &peers[..2] {
            ask(&mut f, &mut q, p, 0, now());
        }
        let ms = Duration::from_millis;
        let saturated = (2_000_000, 1.0);
        let mut t = alloc_check(&mut f, &mut q, now(), &[], ms(0), saturated);
        t = alloc_check(&mut f, &mut q, t, &[peers[0]], ms(20), saturated);
        t = alloc_check(&mut f, &mut q, t, &[peers[0]], ms(20), saturated);
        assert!(ask(&mut f, &mut q, peers[1], 0, t));
        t = alloc_check(&mut f, &mut q, t, &peers[..2], ms(20), saturated);
        push_to(&mut f, peers[1], t - ms(1500), t, Some(ms(20)));
        t = alloc_check(&mut f, &mut q, t, &peers[..2], ms(20), saturated);
        assert_eq!(f.sched.seed_allocation(t).unwrap().window, 3);
        f.sched.set_utilization_targets(push::UtilizationTargets {
            shed,
            ..Default::default()
        });
        t = alloc_check(&mut f, &mut q, t, &peers[..2], ms(600), (2_000_000, busy));
        f.sched.seed_allocation(t).unwrap().window
    };
    let shed = |margin| push::UtilizationTargets::scaled(margin).shed;
    assert_eq!(window(shed(1.0), 0.6), 3);
    assert_eq!(window(shed(0.6), 0.6), 1);
    let saturated = crate::upload_meter::SATURATED_READING;
    assert_eq!(window(shed(1.3), saturated), 1);
}

#[test]
fn push_stats_carry_the_reading_the_seeds_budget_was_measured_from() {
    let stats = |budget_busy| {
        let mut f = adaptive_seed(4, 2);
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        for s in 0..4 {
            f.sched
                .handle_stream_request(p, s, Bin(0), Bin(0), now(), &mut q)
                .unwrap();
        }
        let t = now() + Duration::from_secs(1);
        publish(&mut f, now(), t);
        f.sched.set_upload(push::UploadInfo {
            rate: 900_000,
            busy: 1.0,
            budget_busy,
            reading: wrote(1_800_000.0),
            ..Default::default()
        });
        f.sched.run_push(t, &mut q);
        // Not measured yet: no reading.
        assert_eq!(f.sched.push_stats().seed_budget_capacity, 0);
        publish(&mut f, t, t + push::seed::ALLOC_MEASURE);
        let t = t + push::seed::ALLOC_MEASURE;
        f.sched.run_push(t, &mut q);
        let st = f.sched.push_stats();
        (
            st.seed_budget,
            st.seed_budget_capacity,
            st.upload_capacity,
            f.sched.seed_allocation(t).unwrap().budget,
        )
    };
    // The budget pays for 70 % of its reading: six streams' worth of
    // 900 kB/s busy all the time, twelve of twice that once half the busy
    // time waited only for links that hold data back. The relay reading
    // takes the whole busy time either way.
    assert_eq!(stats(None), (6, 900_000, 900_000, 6));
    assert_eq!(stats(Some(0.5)), (12, 1_800_000, 900_000, 12));
}

#[test]
fn seed_weights_follow_the_streams_pushed() {
    let mut f = fixture(SwarmOptions {
        seed: crate::SeedPolicy {
            allocation: crate::SeedAllocation::Admission,
            qos: crate::SeedQos::ByAllocation,
        },
        ..seed_hybrid(4)
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let r = add_ready(&mut f, &mut q, 1);
    let idle = add_ready(&mut f, &mut q, 2);
    for (peer, stream) in [(p, 0), (p, 1), (p, 2), (p, 3), (r, 0)] {
        f.sched
            .handle_stream_request(peer, stream, Bin(0), Bin(0), now(), &mut q)
            .unwrap();
    }
    let mut w = BTreeMap::new();
    w.insert(r, 600);
    assert!(f.sched.seed_weights(&mut w));
    assert_eq!((w[&p], w[&r], w[&idle]), (1000, 600, 50));

    // Equal shares: the weights are reciprocity's alone.
    let f = fixture(seed_hybrid(4));
    assert!(!f.sched.seed_weights(&mut BTreeMap::new()));
}

#[test]
fn hybrid_deadlines_release_to_pull_and_silence_prunes() {
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let parent = ready_channel(&mut f, &mut q);
    let other = add_ready(&mut f, &mut q, 1);
    f.sched.s.first_chunk_set = true;

    // Subscribed to `parent`, which opened the stream.
    assert!(f.sched.do_stream_sub(parent, 0, Bin(0)));
    assert_eq!(
        f.sched.handle_stream_open(parent, 0, Bin(0), now(), &mut q),
        Ok(StreamOpenOutcome::Accepted)
    );
    assert_eq!(f.sched.push_stats().parents, vec![Some(parent)]);

    // `other` announces chunks 0..=3: they are expected from the parent
    // (marked requested, with a deadline), so nobody pulls them.
    f.sched.handle_have(other, Bin::new(2, 0), now());
    assert!(f.sched.s.request_bins.filled_at(Bin::new(2, 0)));
    let deadline = f.sched.next_push_deadline().unwrap();
    assert!(deadline >= now() + push::DEADLINE_INITIAL, "{deadline:?}");
    assert!(
        !next_messages(&mut f, other, now())
            .iter()
            .any(|m| matches!(m, Message::Request(_)))
    );

    // At the deadline they go to pull, as misses, and every channel gets a
    // write cycle at once.
    f.sched
        .expire_push(deadline - Duration::MILLISECOND, &mut q);
    assert!(f.sched.s.request_bins.filled_at(Bin::new(2, 0)));
    q.enqueued_now.clear();
    f.sched.expire_push(deadline, &mut q);
    assert!(f.sched.s.request_bins.empty_at(Bin::new(2, 0)));
    assert_eq!(f.sched.push_stats().misses, 4);
    assert!(q.enqueued_now.iter().any(|&(p, _)| p == other));
    let requests = next_messages(&mut f, other, deadline)
        .iter()
        .filter(|m| matches!(m, Message::Request(_)))
        .count();
    assert_eq!(requests, 4);
    // Four misses in 300 ms don't prune ...
    assert_eq!(f.sched.push_stats().parents, vec![Some(parent)]);

    // ... but a parent silent for a second does: STREAM_CANCEL, and its
    // later chunks are pulled.
    let later = now() + push::PRUNE_SILENCE;
    f.sched.handle_have(other, Bin::new(2, 1), later);
    let deadline = f.sched.next_push_deadline().unwrap();
    f.sched.expire_push(deadline, &mut q);
    let st = f.sched.push_stats();
    assert_eq!((st.parents, st.pruned, st.misses), (vec![None], 1, 8));
    assert!(
        next_messages(&mut f, parent, deadline)
            .iter()
            .any(|m| matches!(m, Message::StreamCancel(c) if c.stream == 0))
    );
    // The pruned parent is backed off: the next check picks `other`.
    f.sched
        .run_push(deadline + push::PARENT_CHECK_INTERVAL, &mut q);
    assert!(
        next_messages(&mut f, other, deadline)
            .iter()
            .any(|m| matches!(m, Message::StreamRequest(r) if r.stream == 0))
    );
}

#[test]
fn the_parent_log_keeps_each_change_of_a_parent() {
    use push::ParentWhy::{Lost, Open, Prune, Shed, Switch};
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let a = ready_channel(&mut f, &mut q);
    let b = add_ready(&mut f, &mut q, 1);
    f.sched.s.first_chunk_set = true;
    f.sched.set_parent_log(true);
    let open = |f: &mut Fixture, q: &mut MockQueue, peer| {
        assert!(f.sched.do_stream_sub(peer, 0, Bin(0)));
        assert_eq!(
            f.sched.handle_stream_open(peer, 0, Bin(0), now(), q),
            Ok(StreamOpenOutcome::Accepted)
        );
    };
    open(&mut f, &mut q, a);
    // A graft of `b` opens before `a` is cancelled.
    open(&mut f, &mut q, b);
    f.sched
        .handle_stream_close(b, 0, Bin(0), now(), &mut q)
        .unwrap();
    open(&mut f, &mut q, a);
    let swarm = &f.swarm;
    assert!(f.sched.cancel_stream_sub(a, 0, swarm, now(), &mut q));
    open(&mut f, &mut q, b);
    f.sched.close_channel(b, &f.swarm, now(), &mut q);
    // Changes only: a repeat OPEN from the parent is none.
    open(&mut f, &mut q, a);
    open(&mut f, &mut q, a);
    let mut got = (Vec::new(), 0);
    f.sched.take_parent_log().take_into(&mut got);
    let got: Vec<_> = got.0.iter().map(|c| (c.stream, c.parent, c.why)).collect();
    assert_eq!(
        got,
        [
            (0, Some(a), Open),
            (0, Some(b), Switch),
            (0, None, Shed),
            (0, Some(a), Open),
            (0, None, Prune),
            (0, Some(b), Open),
            (0, None, Lost),
            (0, Some(a), Open),
        ]
    );
    // A new stream loses the parent too.
    f.sched.reset_push(now());
    let mut got = (Vec::new(), 0);
    f.sched.take_parent_log().take_into(&mut got);
    assert_eq!(
        got.0.iter().map(|c| (c.parent, c.why)).collect::<Vec<_>>(),
        [(None, Lost)]
    );
}

/// The decisions the tap recorded since the last call, in order.
fn tapped(f: &mut Fixture) -> Vec<crate::TapEvent> {
    let mut v = Vec::new();
    f.sched.s.tap.drain(&mut |e| v.push(e));
    v
}

#[test]
fn the_tap_gives_misses_and_prunes_their_deadlines_and_rules() {
    let mut f = fixture(hybrid(1));
    f.sched.s.tap.set(true);
    let mut q = MockQueue::default();
    let parent = ready_channel(&mut f, &mut q);
    let other = add_ready(&mut f, &mut q, 1);
    f.sched.s.first_chunk_set = true;
    assert!(f.sched.do_stream_sub(parent, 0, Bin(0)));
    f.sched
        .handle_stream_open(parent, 0, Bin(0), now(), &mut q)
        .unwrap();
    f.sched.handle_have(other, Bin::new(2, 0), now());
    let deadline = f.sched.next_push_deadline().unwrap();
    tapped(&mut f);
    f.sched.expire_push(deadline, &mut q);
    let misses: Vec<_> = tapped(&mut f)
        .into_iter()
        .filter_map(|e| match e.kind {
            TapKind::PushMiss {
                deadline,
                first_seen,
                counted,
                lag,
                ..
            } => Some((e.peer, deadline, first_seen, counted, lag.deadline)),
            _ => None,
        })
        .collect();
    assert_eq!(
        misses,
        vec![(Some(parent), deadline, now(), true, push::DEADLINE_INITIAL); 4]
    );

    // A parent silent for a second is pruned by the silence rule.
    let later = now() + push::PRUNE_SILENCE;
    f.sched.handle_have(other, Bin::new(2, 1), later);
    let deadline = f.sched.next_push_deadline().unwrap();
    f.sched.expire_push(deadline, &mut q);
    let pruned: Vec<_> = tapped(&mut f)
        .into_iter()
        .filter_map(|e| match e.kind {
            TapKind::Pruned { why, .. } => Some((e.peer, why)),
            _ => None,
        })
        .collect();
    let [(peer, why)] = pruned[..] else {
        panic!("{pruned:?}");
    };
    assert_eq!(peer, Some(parent));
    assert!(why.silent && !why.lossy, "{why:?}");
    // Chunk 3 went to pull unrequested, so the next announcement expects
    // it again.
    assert_eq!((why.silent_misses, why.expected, why.pushes), (9, 9, 0));
    assert_eq!(why.since_hit, Some(deadline - now()));
    assert_eq!(why.age, Some(deadline - now()));
    assert_eq!(why.lag.deadline, push::DEADLINE_INITIAL);

    // The next check passes over the backed-off parent and grafts `other`.
    f.sched
        .run_push(deadline + push::PARENT_CHECK_INTERVAL, &mut q);
    let choices: Vec<_> = tapped(&mut f)
        .into_iter()
        .filter_map(|e| match e.kind {
            TapKind::ParentChoice { choice, .. } => Some((e.peer, choice)),
            _ => None,
        })
        .collect();
    let [(peer, c)] = choices[..] else {
        panic!("{choices:?}");
    };
    assert_eq!(peer, Some(other));
    assert_eq!(c.action, crate::ParentAction::Graft);
    assert_eq!(c.best.map(|b| b.0), Some(other));
    assert_eq!((c.runner_up, c.backed_off, c.stale), (None, 1, 0));
    // A graft's stream has no open parent.
    assert_eq!(c.parent, None);
}

#[test]
fn the_tap_gives_admissions_their_rule_and_numbers() {
    let mut f = fixture(hybrid(8));
    f.sched.s.tap.set(true);
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let r = add_ready(&mut f, &mut q, 1);
    let admissions = |f: &mut Fixture| -> Vec<(bool, crate::Admission)> {
        tapped(f)
            .into_iter()
            .filter_map(|e| match e.kind {
                TapKind::Admitted { why, .. } => Some((true, why)),
                TapKind::Rejected { why, .. } => Some((false, why)),
                _ => None,
            })
            .collect()
    };
    f.sched
        .handle_stream_request(p, 2, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    f.sched
        .handle_stream_request(r, 5, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    let got = admissions(&mut f);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[0].0 && got[0].1.rule == crate::AdmitRule::Unmeasured && !got[0].1.extra);
    assert!(!got[1].0 && got[1].1.rule == crate::AdmitRule::Unmeasured && got[1].1.extra);

    // A reading prices nothing before a span is stored to cost a
    // subscriber by.
    f.sched.set_upload(push::UploadInfo {
        rate: 100_000,
        busy: 0.95,
        others: 60_000.0,
        ..Default::default()
    });
    f.sched
        .handle_stream_request(r, 5, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    let got = admissions(&mut f);
    let [(false, a)] = got[..] else {
        panic!("{got:?}");
    };
    assert_eq!(a.rule, crate::AdmitRule::Unmeasured);
    assert_eq!((a.capacity, a.stream_rate), (Some(105_263), 0));

    // Measured: the committed push (here the interior child, and the other
    // swarms') plus a subscriber against the capacity at the extra target.
    store_span(&mut f, now());
    f.sched
        .handle_stream_request(r, 5, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    let got = admissions(&mut f);
    let [(false, a)] = got[..] else {
        panic!("{got:?}");
    };
    assert_eq!(a.rule, crate::AdmitRule::Measured);
    assert_eq!(
        (
            a.upload_rate,
            a.committed,
            a.stream_rate,
            a.capacity,
            a.target_permille,
            a.extra
        ),
        (100_000, 70_240, 10_240, Some(105_263), 500, true)
    );
    assert_eq!(a.stream_children, 0);

    // A scaled target, in thousandths to the nearest: margin 1.3's interior
    // target, 0.7 × 1.3, is 910.
    f.sched
        .set_utilization_targets(push::UtilizationTargets::scaled(1.3));
    let s = add_ready(&mut f, &mut q, 2);
    f.sched
        .handle_stream_request(s, 2, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    let got = admissions(&mut f);
    let [(_, a)] = got[..] else {
        panic!("{got:?}");
    };
    assert_eq!((a.rule, a.extra), (crate::AdmitRule::Measured, false));
    assert_eq!(a.target_permille, 910);
}

#[test]
fn the_tap_gives_a_shed_its_numbers() {
    let mut f = fixture(seed_hybrid(1));
    f.sched.s.tap.set(true);
    let mut q = MockQueue::default();
    ready_channel(&mut f, &mut q);
    for i in 1..4 {
        add_ready(&mut f, &mut q, i);
    }
    for i in 0..4 {
        f.sched
            .handle_stream_request(f.peers[i], 0, Bin(0), Bin(0), now(), &mut q)
            .unwrap();
    }
    let mut t = now();
    for i in 0..11 {
        t = now() + Duration::from_millis(100 + 200 * i);
        f.sched.s.push_consumed(Bin(0), 64, None, t);
    }
    f.sched.set_upload(push::UploadInfo {
        rate: 1_900_000,
        busy: 0.95,
        others: 50_000.0,
        ..Default::default()
    });
    tapped(&mut f);
    f.sched.run_push(t, &mut q);
    let sheds: Vec<_> = tapped(&mut f)
        .into_iter()
        .filter_map(|e| match e.kind {
            TapKind::Shed { why, .. } => Some(why),
            _ => None,
        })
        .collect();
    let [
        crate::Shed::Saturated {
            busy,
            committed,
            others,
            capacity,
            excess,
            count,
        },
    ] = sheds[..]
    else {
        panic!("{sheds:?}");
    };
    assert_eq!((busy, capacity, count, others), (950, 2_000_000, 1, 50_000));
    assert!(excess > 0, "{excess}");
    // The committed push rate as an admission takes it: the four children
    // at a subscriber's cost, and the other swarms'.
    let rate = f.sched.s.stream_rate(t);
    assert_eq!(committed, (4.0 * rate + 50_000.0) as u64);
}

#[test]
fn a_missed_push_is_cancelled_at_its_parent() {
    // What a child gives up on, at a deadline or with the parent, is
    // cancelled at the parent, which drops the pushes it hasn't sent.
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let parent = ready_channel(&mut f, &mut q);
    let other = add_ready(&mut f, &mut q, 1);
    f.sched.s.first_chunk_set = true;
    assert!(f.sched.do_stream_sub(parent, 0, Bin(0)));
    assert_eq!(
        f.sched.handle_stream_open(parent, 0, Bin(0), now(), &mut q),
        Ok(StreamOpenOutcome::Accepted)
    );
    let cancels = |f: &mut Fixture, p: PeerKey, t: Time| -> Vec<Bin> {
        next_messages(f, p, t)
            .iter()
            .filter_map(|m| match m {
                Message::Cancel(c) => Some(c.bin),
                _ => None,
            })
            .collect()
    };

    // Chunks 0..=3 miss their deadline: the parent gets a CANCEL for them,
    // and the peer pull asks for them none.
    f.sched.handle_have(other, Bin::new(2, 0), now());
    let deadline = f.sched.next_push_deadline().unwrap();
    f.sched.expire_push(deadline, &mut q);
    assert_eq!(cancels(&mut f, parent, deadline), vec![Bin::new(2, 0)]);
    assert!(cancels(&mut f, other, deadline).is_empty());

    // Chunks 4..=7 are still expected when we unsubscribe: they go to pull
    // and are cancelled at the parent with the stream.
    f.sched.handle_have(other, Bin::new(2, 1), deadline);
    assert!(
        f.sched
            .cancel_stream_sub(parent, 0, &f.swarm, deadline, &mut q)
    );
    assert!(f.sched.s.request_bins.empty_at(Bin::new(2, 1)));
    let msgs = next_messages(&mut f, parent, deadline);
    assert!(
        msgs.iter()
            .any(|m| matches!(m, Message::StreamCancel(c) if c.stream == 0))
    );
    assert!(
        msgs.iter()
            .any(|m| matches!(m, Message::Cancel(c) if c.bin == Bin::new(2, 1)))
    );
}

#[test]
fn a_missed_push_is_pulled_from_the_others_first() {
    // The parent's answer would queue behind its pushes, so a chunk it
    // missed is left to the other channels for REQUEST_BACKOFF. Another
    // holder, untimed and so counted as quick, is what releases it at the
    // deadline: with none, the push waits for the parent
    // (`a_late_push_waits_while_pull_cant_win`).
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let parent = ready_channel(&mut f, &mut q);
    let other = add_ready(&mut f, &mut q, 1);
    f.sched.s.first_chunk_set = true;
    assert!(f.sched.do_stream_sub(parent, 0, Bin(0)));
    assert_eq!(
        f.sched.handle_stream_open(parent, 0, Bin(0), now(), &mut q),
        Ok(StreamOpenOutcome::Accepted)
    );
    f.sched.handle_have(parent, Bin::new(2, 0), now());
    f.sched.handle_have(other, Bin::new(2, 0), now());
    let deadline = f.sched.next_push_deadline().unwrap();
    f.sched.expire_push(deadline, &mut q);
    let requests = |f: &mut Fixture, t: Time| {
        next_messages(f, parent, t)
            .iter()
            .filter(|m| matches!(m, Message::Request(_)))
            .count()
    };
    assert_eq!(requests(&mut f, deadline), 0);
    assert_eq!(requests(&mut f, deadline + REQUEST_BACKOFF), 4);
}

/// A late push waits for the parent while no other holder is expected to
/// answer before [`push::DEADLINE_MAX`] past the chunk's first
/// announcement, the parent's last chance, looking again every
/// [`push::RELEASE_RECHECK`]; at that cap pull takes it.
#[test]
fn a_late_push_waits_while_pull_cant_win() {
    let mut f = fixture(hybrid(1));
    f.sched.s.tap.set(true);
    let mut q = MockQueue::default();
    let parent = ready_channel(&mut f, &mut q);
    let other = add_ready(&mut f, &mut q, 1);
    f.sched.s.first_chunk_set = true;
    assert!(f.sched.do_stream_sub(parent, 0, Bin(0)));
    assert_eq!(
        f.sched.handle_stream_open(parent, 0, Bin(0), now(), &mut q),
        Ok(StreamOpenOutcome::Accepted)
    );
    let t = now();
    f.sched.handle_have(parent, Bin::new(2, 0), t);
    // `other` holds the chunks too, but answers in two seconds.
    f.sched.handle_have(other, Bin::new(2, 0), t);
    f.sched
        .channels
        .get_mut(&other)
        .unwrap()
        .answer_time
        .sample(Duration::from_secs(2));
    let cap = t + push::DEADLINE_MAX;
    let deadline = f.sched.next_push_deadline().unwrap();
    assert!(deadline + push::RELEASE_RECHECK < cap);
    f.sched.expire_push(deadline, &mut q);
    assert_eq!(f.sched.push_stats().misses, 0);
    assert!(f.sched.s.request_bins.filled_at(Bin::new(2, 0)));
    assert_eq!(
        f.sched.next_push_deadline(),
        Some(deadline + push::RELEASE_RECHECK)
    );
    tapped(&mut f);
    f.sched.expire_push(cap, &mut q);
    assert_eq!(f.sched.push_stats().misses, 4);
    assert!(f.sched.s.request_bins.empty_at(Bin::new(2, 0)));
    // The misses name the deadline the chunks were marked with, not the
    // recheck's that kept them expected past it.
    let missed: Vec<Time> = tapped(&mut f)
        .into_iter()
        .filter_map(|e| match e.kind {
            TapKind::PushMiss { deadline, .. } => Some(deadline),
            _ => None,
        })
        .collect();
    assert_eq!(missed, vec![deadline; 4]);
}

/// A channel leaves a chunk to one expected to deliver it sooner: a peer
/// that answers quickly and, by its announcement lag, will announce the
/// chunk soon. Once that announcement is overdue, the channel asks.
#[test]
fn requests_go_to_whoever_is_expected_to_deliver_first() {
    let ms = Duration::from_millis;
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let slow = add_ready(&mut f, &mut q, 0);
    let fast = add_ready(&mut f, &mut q, 1);
    f.sched.s.first_chunk_set = true;
    let t = now();
    // Both announce chunk 0, `fast` 10 ms later: its announcement lag.
    f.sched.handle_have(slow, Bin(0), t);
    f.sched.handle_have(fast, Bin(0), t + ms(10));
    // `fast` answers in 20 ms; `slow` is untimed, so it expects its
    // request timeout.
    f.sched
        .channels
        .get_mut(&fast)
        .unwrap()
        .answer_time
        .sample(ms(20));
    // `fast`'s request round leaves window room.
    let t1 = t + ms(20);
    assert_eq!(requests_at(&mut f, fast, t1), vec![Bin(0)]);

    // Chunks only `slow` announced, of chunk 0's signature unit, so first
    // seen at `t`: `fast` is expected to announce them 10 ms after that and
    // deliver them 20 ms later.
    f.sched.handle_have(slow, Bin::new(2, 1), t1);
    assert_eq!(f.sched.s.bin_time(Bin(8)), t);
    assert!(requests_at(&mut f, slow, t1).is_empty());
    // Until `fast`'s horizon (its lag's peak or mean plus two deviations,
    // 20 ms) and the slack are past, while `fast` has room; then `slow`
    // asks.
    let horizon = t + ms(20) + PREDICT_SLACK;
    assert!(requests_at(&mut f, fast, horizon).is_empty());
    assert!(requests_at(&mut f, slow, horizon).is_empty());
    let late = horizon + ms(1);
    assert!(requests_at(&mut f, fast, late).is_empty());
    assert_eq!(requests_at(&mut f, slow, late).len(), 4);
}

/// Answers queue below pushes, a hybrid swarm's apart for the answer gate
/// ([`crate::swarm_controller::legacy::answer_gate`]); a CANCEL takes them from the same queue.
#[test]
fn answers_queue_by_push_mode() {
    for (options, pri) in [
        (pull(), PeerPriority::Low),
        (hybrid(1), PeerPriority::Scavenger),
    ] {
        let mut f = fixture(options);
        let mut q = MockQueue::default();
        let p = add_ready(&mut f, &mut q, 0);
        assert!(
            f.sched
                .handle_request(p, Bin(2), f.swarm.store().window_start(), now(), &mut q)
        );
        assert_eq!(q.pushed, [(p, Bin(2), pri)]);
        f.sched.handle_cancel(p, Bin(2), Bin(0), now(), &mut q);
        assert_eq!(q.removed, [(p, Bin(2), pri)]);
    }
}

#[test]
fn a_cancelled_push_is_not_sent() {
    // A CANCEL drops its chunk's push at write time, whenever the push was
    // queued; a request after it is still answered. Only bins in our
    // window count.
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let child = ready_channel(&mut f, &mut q);
    let ms = Duration::from_millis;
    let t = now();
    f.sched.handle_cancel(child, Bin(2), Bin(0), now(), &mut q);
    assert!(
        q.removed
            .contains(&(child, Bin(2), PeerPriority::Scavenger))
    );
    assert!(f.sched.push_unwanted(child, Bin(2), t - ms(100), t));
    assert!(
        f.sched
            .push_unwanted(child, Bin(2), t + ms(100), t + ms(100))
    );
    assert!(!f.sched.push_unwanted(child, Bin(4), t, t));
    assert_eq!(f.sched.push_stats().suppressed, 2);
    // A stale push is stale first.
    assert!(
        f.sched
            .push_unwanted(child, Bin(2), t, t + push::PUSH_STALE + ms(1))
    );
    let st = f.sched.push_stats();
    assert_eq!((st.suppressed, st.stale_drops), (2, 1));
    assert!(
        f.sched
            .handle_request(child, Bin(2), f.swarm.store().window_start(), t, &mut q)
    );
    assert_eq!(
        q.pushed.last(),
        Some(&(child, Bin(2), PeerPriority::Scavenger))
    );

    // Behind the window, past a live window beyond our newest chunk, or
    // wider than a window: ignored.
    let past = Bin(f.sched.s.live_window.0 + 2);
    for (b, window_start) in [(Bin(6), Bin(8)), (past, Bin(0)), (Bin::ALL, Bin(0))] {
        f.sched.handle_cancel(child, b, window_start, now(), &mut q);
    }
    assert!(!f.sched.push_unwanted(child, Bin(6), t, t));
    assert!(!f.sched.push_unwanted(child, past, t, t));
    // GC forgets the cancels behind the window.
    f.sched.gc_push(Bin(4));
    assert!(!f.sched.push_unwanted(child, Bin(2), t, t));
}

#[test]
fn hybrid_cancels_unsolicited_pushes() {
    // A peer pushing a stream we don't take from it (a lost STREAM_CANCEL,
    // an old parent) gets another STREAM_CANCEL, at most once a second.
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    for (i, t) in [(0u64, now()), (1, now()), (2, now() + Duration::SECOND)] {
        let b = Bin(i * 2);
        f.sched.consume(b, t, &f.swarm, &mut q);
        f.sched
            .handle_data(p, b, t, None, true, true, t, Bin(0), &mut q);
        let cancels = next_messages(&mut f, p, t)
            .iter()
            .filter(|m| matches!(m, Message::StreamCancel(_)))
            .count();
        assert_eq!(cancels, usize::from(i != 1), "{i}");
    }
    assert_eq!(f.sched.push_stats().unsolicited, 3);
}

#[test]
fn hybrid_declines_opens_far_past_the_request() {
    // An open whose start is far past the request would never be expected
    // to deliver, so it could squat on the stream: it counts as a decline.
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
    // An honest parent whose tail is that far on sends it too: it isn't
    // rejected input.
    let far = Bin(f.sched.s.live_window.0 + 2);
    assert_eq!(
        f.sched.handle_stream_open(p, 0, far, now(), &mut q),
        Ok(StreamOpenOutcome::Stale)
    );
    let st = f.sched.push_stats();
    assert_eq!((st.parents, st.declined, st.opens), (vec![None], 1, 0));
    assert_eq!(f.sched.channels[&p].request_streams[0], Bin::NONE);
    assert!(
        next_messages(&mut f, p, now())
            .iter()
            .any(|m| matches!(m, Message::StreamCancel(_)))
    );
    // A later open from the same peer is ignored: we asked it once.
    assert_eq!(
        f.sched.handle_stream_open(p, 0, Bin(0), now(), &mut q),
        Ok(StreamOpenOutcome::Stale)
    );
    assert_eq!(f.sched.push_stats().opens, 0);
}

#[test]
fn hybrid_accepts_the_latest_requests_open_after_an_earlier_ones() {
    // A parent whose uplink is out answers late: its OPEN for an earlier
    // request arrives after we asked again, more than a window on, and the
    // latest request's OPEN follows. Both answer requests of ours.
    for cancelled in [false, true] {
        let mut f = fixture(hybrid(1));
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        let swarm = Swarm::new(f.swarm.id().clone(), f.swarm.options().clone()).unwrap();
        let window = f.sched.s.live_window.0;
        let latest = Bin(window * 2);
        assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
        if cancelled {
            assert!(f.sched.cancel_stream_sub(p, 0, &swarm, now(), &mut q));
        }
        assert!(f.sched.do_stream_sub(p, 0, latest));
        for b in [Bin(0), latest] {
            assert_eq!(
                f.sched.handle_stream_open(p, 0, b, now(), &mut q),
                Ok(StreamOpenOutcome::Accepted),
                "cancelled {cancelled}, open at {b:?}"
            );
        }
        let st = f.sched.push_stats();
        assert_eq!((st.parents, st.declined), (vec![Some(p)], 0));
        // The bound still holds past the latest request.
        assert_eq!(
            f.sched
                .handle_stream_open(p, 0, Bin(latest.0 + window + 2), now(), &mut q),
            Ok(StreamOpenOutcome::Stale)
        );
    }
}

#[test]
fn an_open_that_crossed_our_cancel_is_stale_not_rejected() {
    // A STREAM_REQUEST goes unanswered for the open timeout, we cancel it,
    // and the parent's STREAM_OPEN arrives after the cancel. Honest peers
    // race there; it isn't rejected input.
    for options in [eight_streams(), hybrid(8)] {
        let hybrid = options.push_mode == PushMode::Hybrid;
        let mut f = fixture(options);
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        let mut swarm = Swarm::new(f.swarm.id().clone(), f.swarm.options().clone()).unwrap();
        assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
        assert!(f.sched.cancel_stream_sub(p, 0, &swarm, now(), &mut q));
        assert_eq!(
            f.sched.handle_stream_open(p, 0, Bin(0), now(), &mut q),
            Ok(StreamOpenOutcome::Stale),
            "hybrid {hybrid}"
        );
        // So is a later one on the stream: nothing tells an OPEN's request.
        assert_eq!(
            f.sched.handle_stream_open(p, 0, Bin(0), now(), &mut q),
            Ok(StreamOpenOutcome::Stale),
            "hybrid {hybrid}"
        );
        // An open for a stream we never asked for stays rejected.
        assert_eq!(
            f.sched.handle_stream_open(p, 1, Bin(0), now(), &mut q),
            Ok(StreamOpenOutcome::Rejected)
        );
        // A request the peer answered (OPEN, then our cancel) was asked too.
        assert!(f.sched.do_stream_sub(p, 2, Bin(0)));
        assert_eq!(
            f.sched.handle_stream_open(p, 2, Bin(0), now(), &mut q),
            Ok(StreamOpenOutcome::Accepted)
        );
        assert!(f.sched.cancel_stream_sub(p, 2, &swarm, now(), &mut q));
        assert_eq!(
            f.sched.handle_stream_open(p, 2, Bin(0), now(), &mut q),
            Ok(StreamOpenOutcome::Stale),
            "hybrid {hybrid}"
        );
        // And one it declined (CLOSE) before our cancel.
        assert!(f.sched.do_stream_sub(p, 3, Bin(0)));
        f.sched
            .handle_stream_close(p, 3, Bin(0), now(), &mut q)
            .unwrap();
        f.sched.cancel_stream_sub(p, 3, &swarm, now(), &mut q);
        assert_eq!(
            f.sched.handle_stream_open(p, 3, Bin(0), now(), &mut q),
            Ok(StreamOpenOutcome::Stale),
            "hybrid {hybrid}"
        );
        f.sched.run(now(), &mut swarm, &mut q);
    }
}

/// The STREAM_CANCELs `peer`'s channel writes next.
fn next_cancels(f: &mut Fixture, peer: PeerKey) -> usize {
    next_messages(f, peer, now())
        .iter()
        .filter(|m| matches!(m, Message::StreamCancel(_)))
        .count()
}

#[test]
fn an_open_after_a_close_of_an_earlier_request_is_cancelled_once() {
    // Request, cancel, request again: the CLOSE of the first request ends
    // our wait for the second, whose OPEN then finds the request standing.
    // The peer holds a subscription we don't take, so it gets one cancel.
    for options in [eight_streams(), hybrid(8)] {
        let hybrid = options.push_mode == PushMode::Hybrid;
        let mut f = fixture(options);
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        let swarm = Swarm::new(f.swarm.id().clone(), f.swarm.options().clone()).unwrap();
        assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
        next_messages(&mut f, p, now());
        assert!(f.sched.cancel_stream_sub(p, 0, &swarm, now(), &mut q));
        next_messages(&mut f, p, now());
        assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
        next_messages(&mut f, p, now());
        f.sched
            .handle_stream_close(p, 0, Bin(0), now(), &mut q)
            .unwrap();
        assert_eq!(next_cancels(&mut f, p), 0, "hybrid {hybrid}");

        q.enqueued_now.clear();
        assert_eq!(
            f.sched.handle_stream_open(p, 0, Bin(0), now(), &mut q),
            Ok(StreamOpenOutcome::Stale),
            "hybrid {hybrid}"
        );
        assert_eq!(q.enqueued_now.len(), 1, "hybrid {hybrid}");
        assert_eq!(next_cancels(&mut f, p), 1, "hybrid {hybrid}");
        assert_eq!(f.sched.stats().stream_sources, 0, "hybrid {hybrid}");

        assert_eq!(
            f.sched.handle_stream_open(p, 0, Bin(0), now(), &mut q),
            Ok(StreamOpenOutcome::Stale),
            "hybrid {hybrid}"
        );
        assert_eq!(next_cancels(&mut f, p), 0, "hybrid {hybrid}");
    }
}

#[test]
fn answers_to_two_cancelled_requests_are_stale() {
    for options in [eight_streams(), hybrid(8)] {
        let hybrid = options.push_mode == PushMode::Hybrid;
        let mut f = fixture(options);
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        let swarm = Swarm::new(f.swarm.id().clone(), f.swarm.options().clone()).unwrap();
        for _ in 0..2 {
            assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
            next_messages(&mut f, p, now());
            assert!(f.sched.cancel_stream_sub(p, 0, &swarm, now(), &mut q));
            next_messages(&mut f, p, now());
        }
        f.sched
            .handle_stream_close(p, 0, Bin(0), now(), &mut q)
            .unwrap();
        assert_eq!(
            f.sched.handle_stream_open(p, 0, Bin(0), now(), &mut q),
            Ok(StreamOpenOutcome::Stale),
            "hybrid {hybrid}"
        );
        assert_eq!(next_cancels(&mut f, p), 0, "hybrid {hybrid}");
    }
}

#[test]
fn an_open_at_none_after_our_cancel_is_stale() {
    for options in [eight_streams(), hybrid(8)] {
        let hybrid = options.push_mode == PushMode::Hybrid;
        let mut f = fixture(options);
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        let swarm = Swarm::new(f.swarm.id().clone(), f.swarm.options().clone()).unwrap();
        assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
        next_messages(&mut f, p, now());
        assert!(f.sched.cancel_stream_sub(p, 0, &swarm, now(), &mut q));
        next_messages(&mut f, p, now());
        assert_eq!(
            f.sched.handle_stream_open(p, 0, Bin::NONE, now(), &mut q),
            Ok(StreamOpenOutcome::Stale),
            "hybrid {hybrid}"
        );
    }
}

#[test]
fn a_stream_sub_waits_for_the_handshake() {
    // A STREAM_OPEN before the peer's handshake is ignored, so a request
    // sent before it could go unanswered.
    for options in [eight_streams(), hybrid(8)] {
        let hybrid = options.push_mode == PushMode::Hybrid;
        let mut f = fixture(options);
        let mut q = MockQueue::default();
        let p = f.peers[0];
        f.sched.add_channel(p, &[], now(), &mut q);
        let requests = |f: &mut Fixture| {
            next_messages(f, p, now())
                .iter()
                .filter(|m| matches!(m, Message::StreamRequest(_)))
                .count()
        };

        assert!(!f.sched.do_stream_sub(p, 0, Bin(0)), "hybrid {hybrid}");
        assert_eq!(f.sched.channels[&p].request_streams[0], Bin::NONE);
        assert_eq!(f.sched.stats().stream_sources, 0);
        assert_eq!(f.sched.push_stats().requests_sent, 0);
        assert_eq!(requests(&mut f), 0, "hybrid {hybrid}");

        f.sched.handle_handshake(p, 1 << 16);
        assert!(f.sched.do_stream_sub(p, 0, Bin(0)), "hybrid {hybrid}");
        assert_eq!(requests(&mut f), 1, "hybrid {hybrid}");
    }
}

#[test]
fn an_open_before_the_handshake_is_ignored() {
    // Without the peer's handshake no request of ours can be waiting for
    // the open. After a restart, opens answering the old stream's requests
    // arrive here, so they don't count as rejected either.
    for options in [eight_streams(), hybrid(8)] {
        let hybrid = options.push_mode == PushMode::Hybrid;
        let mut f = fixture(options);
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        assert!(f.sched.do_stream_sub(p, 0, Bin(0)));
        f.sched.reset(now(), &mut q);

        // A channel with no handshake yet, and a peer with no channel.
        let fresh = f.peers[1];
        f.sched.add_channel(fresh, &[], now(), &mut q);
        for peer in [p, fresh, f.peers[2]] {
            assert_eq!(
                f.sched.handle_stream_open(peer, 0, Bin(0), now(), &mut q),
                Ok(StreamOpenOutcome::BeforeHandshake),
                "hybrid {hybrid}"
            );
        }
        assert_eq!(f.sched.channels[&p].request_streams[0], Bin::NONE);
        assert_eq!(f.sched.stats().stream_sources, 0);
        assert!(f.sched.push_stats().parents.iter().all(Option::is_none));
    }
}

#[test]
fn bins_whose_integrity_overflows_an_empty_frame_are_split() {
    // SIGN_ALL sends a signature per chunk. The frame holds both chunks of
    // a two-chunk bin but only one signature, so the bin's left chunk goes
    // out and its right chunk goes back to the queue.
    let (mut writer, mut swarm) = crate::Writer::new(
        crate::WriterOptions {
            swarm_options: SwarmOptions {
                integrity: crate::integrity::VerifierOptions {
                    protection_method: ProtectionMethod::SIGN_ALL,
                    ..crate::integrity::VerifierOptions::default_options()
                },
                ..Default::default()
            },
            key: strims_crypto::key_from_seed(&[5; 32]),
        },
        now(),
    )
    .unwrap();
    let chunk_size = swarm.options().chunk_size;
    writer
        .write(&mut swarm, now(), &vec![7; 2 * chunk_size])
        .unwrap();
    let mut f = fixture_with(swarm);
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);

    let mut scratch = vec![0u8; 2 * chunk_size];
    let mut w = crate::codec::Writer::new(&mut scratch);
    let one_chunk = f
        .swarm
        .write_integrity(Bin(0), &Map::new(), &mut w)
        .unwrap()
        + f.swarm.write_data(Bin(0), now(), &mut w).unwrap();
    let header = crate::codec::ChannelHeader {
        channel: 1,
        length: 0,
    }
    .byte_len();
    let mut buf = vec![0u8; header + one_chunk + chunk_size];
    let mut cw = MeteredWriter::new(&mut buf, 1);
    let b = Bin::new(1, 0);
    assert_eq!(
        f.sched.write_data(
            p,
            b,
            now(),
            PeerPriority::Low,
            now(),
            &f.swarm,
            &mut cw,
            true,
            &mut q
        ),
        Ok(b.left())
    );
    assert_eq!(q.pushed_front, vec![(p, b.right(), PeerPriority::Low)]);

    let (n, _) = cw.finish(&mut ChannelMetrics::default());
    let cfg = f.swarm.reader_config();
    let msgs: Vec<_> = crate::codec::FrameReader::new(&buf[..n])
        .flat_map(|c| Reader::new(cfg, c.unwrap().1).map(Result::unwrap))
        .collect();
    assert!(
        matches!(
            msgs[..],
            [
                Message::SignedIntegrity(crate::codec::SignedIntegrity { bin: Bin(0), .. }),
                Message::Data(crate::codec::Data { bin: Bin(0), .. }),
            ]
        ),
        "{msgs:?}"
    );
}

#[test]
fn pushes_leave_out_the_integrity_the_channel_sent() {
    // Eight chunks a signature: the first push carries the signature and
    // three uncles, the next ones only what the chunks sent before don't
    // give the peer. An answer goes against the peer's HAVEs alone.
    let (mut writer, mut swarm) = crate::Writer::new(
        crate::WriterOptions {
            swarm_options: SwarmOptions {
                chunk_size: 1024,
                chunks_per_signature: 8,
                ..Default::default()
            },
            key: strims_crypto::key_from_seed(&[5; 32]),
        },
        now(),
    )
    .unwrap();
    writer.write(&mut swarm, now(), &[7; 8 * 1024]).unwrap();
    let mut f = fixture_with(swarm);
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    let cfg = f.swarm.reader_config();
    let mut write = |f: &mut Fixture, b: Bin, pri: PeerPriority| {
        let mut buf = vec![0u8; 4096];
        let mut cw = MeteredWriter::new(&mut buf, 1);
        let r = f
            .sched
            .write_data(p, b, now(), pri, now(), &f.swarm, &mut cw, true, &mut q);
        assert_eq!(r, Ok(b));
        let (n, _) = cw.finish(&mut ChannelMetrics::default());
        let msgs: Vec<_> = crate::codec::FrameReader::new(&buf[..n])
            .flat_map(|c| Reader::new(cfg, c.unwrap().1).map(Result::unwrap))
            .collect();
        let signed = msgs
            .iter()
            .filter(|m| matches!(m, Message::SignedIntegrity(_)))
            .count();
        let uncles = msgs
            .iter()
            .filter(|m| matches!(m, Message::Integrity(_)))
            .count();
        (signed, uncles)
    };
    let pushed: Vec<_> = (0..4)
        .map(|i| write(&mut f, Bin(2 * i), PeerPriority::High))
        .collect();
    assert_eq!(pushed, [(1, 3), (0, 0), (0, 1), (0, 0)]);
    assert_eq!(write(&mut f, Bin(2), PeerPriority::Low), (1, 3));
}

// --- reports --------------------------------------------------------------

/// A report entry's stream, hits, late pushes, misses, oldest miss and
/// parent id.
type ReportEntry = (u16, u64, u64, u64, Option<Bin>, Vec<u8>);

/// The ANNOUNCE entries `peer`'s channel writes next.
fn reports(f: &mut Fixture, peer: PeerKey, t: Time) -> Vec<ReportEntry> {
    next_messages(f, peer, t)
        .iter()
        .filter_map(|m| match m {
            Message::Announce(a) if !a.is_ask() => Some(
                a.iter()
                    .map(|e| {
                        let id = e.parent.to_vec();
                        (e.stream, e.hits, e.late, e.misses, e.oldest_miss, id)
                    })
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn a_viewer_reports_its_parents_to_every_neighbour_that_asked() {
    let mut f = fixture(hybrid(2));
    let mut q = MockQueue::default();
    let parent = ready_channel(&mut f, &mut q);
    let other = add_ready(&mut f, &mut q, 1);
    let asker = add_ready(&mut f, &mut q, 2);
    f.sched.s.first_chunk_set = true;
    assert!(f.sched.do_stream_sub(parent, 0, Bin(0)));
    assert_eq!(
        f.sched.handle_stream_open(parent, 0, Bin(0), now(), &mut q),
        Ok(StreamOpenOutcome::Accepted)
    );
    // `other` announces chunks `first..first + 4`: the parent pushes the
    // first of stream 0, and the second misses its deadline.
    let batch = |f: &mut Fixture, q: &mut MockQueue, first: u64, t: Time| {
        f.sched.handle_have(other, Bin::new(2, first / 4), t);
        let b = Bin(2 * first);
        f.sched.consume(b, t, &f.swarm, q);
        f.sched
            .handle_data(parent, b, t, None, true, true, t, Bin(0), q);
        let deadline = f.sched.next_push_deadline().unwrap();
        f.sched.expire_push(deadline, q);
        deadline
    };
    let ms = Duration::from_millis;
    batch(&mut f, &mut q, 0, now() + ms(10));

    // Nobody asked: the tick sends nothing, and the tallies start over.
    let tick = now() + push::REPORT_INTERVAL;
    f.sched.run_push(tick, &mut q);
    for p in [parent, other, asker] {
        assert!(reports(&mut f, p, tick).is_empty());
    }

    // Once asked, a report per interval to each that asked, leaving out
    // the entries about its receiver: here, all of the parent's.
    for p in [asker, parent] {
        assert!(f.sched.handle_announce(p, Announce::ASK, tick));
    }
    let deadline = batch(&mut f, &mut q, 4, tick + ms(10));
    let tick = tick + push::REPORT_INTERVAL;
    assert!(deadline < tick);
    f.sched.run_push(tick, &mut q);
    // Chunk 6 missed.
    assert_eq!(
        reports(&mut f, asker, tick),
        vec![(0, 1, 0, 1, Some(Bin(12)), vec![1])]
    );
    assert!(reports(&mut f, parent, tick).is_empty());
    assert!(reports(&mut f, other, tick).is_empty());
    f.sched.run_push(tick + push::REPORT_INTERVAL, &mut q);
    assert!(reports(&mut f, asker, tick + push::REPORT_INTERVAL).is_empty());

    // A parent silent for a second is pruned, and still reported.
    let t = tick + push::REPORT_INTERVAL + ms(100);
    f.sched.handle_have(other, Bin::new(3, 1), t);
    let deadline = f.sched.next_push_deadline().unwrap();
    f.sched.expire_push(deadline, &mut q);
    assert_eq!(f.sched.push_stats().pruned, 1);
    let tick = deadline.max(tick + push::REPORT_INTERVAL * 2);
    f.sched.run_push(tick, &mut q);
    // Chunks 8 to 14 of stream 0 missed: the entry names the oldest.
    assert_eq!(
        reports(&mut f, asker, tick),
        vec![(0, 0, 0, 4, Some(Bin(16)), vec![1])]
    );
}

/// A push that fails verification is a miss of its chunk, which the
/// report names when it is the oldest.
#[test]
fn a_report_names_an_invalid_push_as_a_miss() {
    let mut f = fixture(hybrid(2));
    let mut q = MockQueue::default();
    let parent = ready_channel(&mut f, &mut q);
    let other = add_ready(&mut f, &mut q, 1);
    let asker = add_ready(&mut f, &mut q, 2);
    f.sched.s.first_chunk_set = true;
    assert!(f.sched.do_stream_sub(parent, 0, Bin(0)));
    assert_eq!(
        f.sched.handle_stream_open(parent, 0, Bin(0), now(), &mut q),
        Ok(StreamOpenOutcome::Accepted)
    );
    assert!(f.sched.handle_announce(asker, Announce::ASK, now()));
    // `other` announces chunks 0..4: the parent's push of chunk 0 fails
    // verification, and chunk 2, the other of stream 0, misses its
    // deadline.
    let t = now() + Duration::from_millis(10);
    f.sched.handle_have(other, Bin::new(2, 0), t);
    f.sched
        .handle_data(parent, Bin(0), t, None, false, true, t, Bin(0), &mut q);
    let deadline = f.sched.next_push_deadline().unwrap();
    f.sched.expire_push(deadline, &mut q);
    let tick = now() + push::REPORT_INTERVAL;
    assert!(deadline < tick);
    f.sched.run_push(tick, &mut q);
    assert_eq!(
        reports(&mut f, asker, tick),
        vec![(0, 0, 0, 2, Some(Bin(0)), vec![1])]
    );
}

/// A report entry's stream, hits, misses, delays and parent.
type DelayEntry = (u16, u64, u64, Delays, Delays, Vec<u8>);

/// The report `peer`'s channel writes next: its entries and its stream
/// items.
fn report_delays(
    f: &mut Fixture,
    peer: PeerKey,
    t: Time,
) -> (Vec<DelayEntry>, Vec<AnnounceStream>) {
    let mut entries = Vec::new();
    let mut streams = Vec::new();
    for m in next_messages(f, peer, t) {
        if let Message::Announce(a) = m {
            entries.extend(a.iter().map(|e| {
                let id = e.parent.to_vec();
                (e.stream, e.hits, e.misses, e.hit_delays, e.repairs, id)
            }));
            streams.extend(a.streams());
        }
    }
    (entries, streams)
}

/// A viewer whose clock reads `shift` ms past the seed's: its report on a
/// parent's hit and miss and its first copies.
fn viewer_delays(shift: i64) {
    let mut f = fixture(hybrid(2));
    let mut q = MockQueue::default();
    let parent = ready_channel(&mut f, &mut q);
    let other = add_ready(&mut f, &mut q, 1);
    let asker = add_ready(&mut f, &mut q, 2);
    f.sched.s.first_chunk_set = true;
    assert!(f.sched.do_stream_sub(parent, 0, Bin(0)));
    assert_eq!(
        f.sched.handle_stream_open(parent, 0, Bin(0), now(), &mut q),
        Ok(StreamOpenOutcome::Accepted)
    );
    assert!(f.sched.handle_announce(asker, Announce::ASK, now()));
    let ms = Duration::from_millis;
    // The seed signed the unit as the viewer's clock read `now()`; its own
    // read `shift` less.
    let signed = now() - ms(shift);
    let data = |f: &mut Fixture, q: &mut MockQueue, from: PeerKey, b: Bin, t: Time, new: bool| {
        if new {
            f.sched.consume(b, t, &f.swarm, q);
        }
        f.sched
            .handle_data(from, b, t, Some(signed), true, new, t, Bin(0), q);
    };
    // `other` announces chunks 0..4: 0 and 2 of stream 0, expected from
    // the parent.
    f.sched.handle_have(other, Bin::new(2, 0), now() + ms(10));
    // The parent pushes chunk 0, 30 ms after signing: a hit and a first
    // copy. A second copy is neither.
    data(&mut f, &mut q, parent, Bin(0), now() + ms(30), true);
    data(&mut f, &mut q, other, Bin(0), now() + ms(35), false);
    // `other` sends chunk 1, of stream 1.
    data(&mut f, &mut q, other, Bin(2), now() + ms(60), true);
    // Chunk 2 misses its deadline, and comes from `other` 100 ms later: its
    // repair.
    let deadline = f.sched.next_push_deadline().unwrap();
    f.sched.expire_push(deadline, &mut q);
    let repair = deadline + ms(100);
    data(&mut f, &mut q, other, Bin(4), repair, true);
    let r = (repair - now()).as_millis();
    let tick = now() + push::REPORT_INTERVAL;
    assert!(repair < tick);
    f.sched.run_push(tick, &mut q);
    let at = |samples: &[i64]| {
        let mut d = Delays::default();
        for &x in samples {
            d.sample(x + shift);
        }
        d
    };
    let (entries, streams) = report_delays(&mut f, asker, tick);
    assert_eq!(
        entries,
        vec![(0, 1, 1, at(&[30]), at(&[r]), vec![1])],
        "{shift} ms"
    );
    assert_eq!(
        streams,
        vec![
            AnnounceStream {
                stream: 0,
                first: at(&[30, r]),
            },
            AnnounceStream {
                stream: 1,
                first: at(&[60]),
            },
        ],
        "{shift} ms"
    );
    // Then every sum starts over, and a node with nothing to report sends
    // nothing.
    f.sched.run_push(tick + push::REPORT_INTERVAL, &mut q);
    assert_eq!(
        report_delays(&mut f, asker, tick + push::REPORT_INTERVAL),
        (vec![], vec![])
    );
}

#[test]
fn a_viewer_reports_the_one_way_delays_of_its_first_copies() {
    viewer_delays(0);
    // Its clock's offset shifts every delay alike.
    viewer_delays(5_000);
    viewer_delays(-5_000);
}

#[test]
fn a_viewer_without_parents_still_reports_its_first_copies() {
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let from = ready_channel(&mut f, &mut q);
    let asker = add_ready(&mut f, &mut q, 1);
    assert!(f.sched.handle_announce(asker, Announce::ASK, now()));
    let t = now() + Duration::from_millis(80);
    f.sched.consume(Bin(0), t, &f.swarm, &mut q);
    f.sched
        .handle_data(from, Bin(0), t, Some(now()), true, true, t, Bin(0), &mut q);
    let tick = now() + push::REPORT_INTERVAL;
    f.sched.run_push(tick, &mut q);
    let (entries, streams) = report_delays(&mut f, asker, tick);
    assert!(entries.is_empty());
    assert_eq!(
        streams,
        vec![AnnounceStream {
            stream: 0,
            first: delays(1, 80),
        }]
    );
}

#[test]
fn a_verified_unit_tells_when_it_was_signed() {
    let signed = now() + Duration::from_millis(1234);
    let (mut writer, mut swarm) = crate::Writer::new(
        crate::WriterOptions {
            swarm_options: SwarmOptions {
                chunk_size: 1024,
                chunks_per_signature: 8,
                ..Default::default()
            },
            key: strims_crypto::key_from_seed(&[5; 32]),
        },
        now(),
    )
    .unwrap();
    writer.write(&mut swarm, signed, &[7; 8 * 1024]).unwrap();
    for b in [Bin(0), Bin(14), Bin::new(3, 0)] {
        assert_eq!(swarm.verifier().signed_at(b), Some(signed), "{b}");
    }
    assert_eq!(swarm.verifier().signed_at(Bin(16)), None);
}

#[test]
fn an_ask_lapses_after_the_lease() {
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let parent = ready_channel(&mut f, &mut q);
    let other = add_ready(&mut f, &mut q, 1);
    let asker = add_ready(&mut f, &mut q, 2);
    f.sched.s.first_chunk_set = true;
    assert!(f.sched.do_stream_sub(parent, 0, Bin(0)));
    f.sched
        .handle_stream_open(parent, 0, Bin(0), now(), &mut q)
        .unwrap();
    assert!(f.sched.handle_announce(asker, Announce::ASK, now()));
    // A push a second, reported while the ask lasts.
    for i in 0..12 {
        let t = now() + push::REPORT_INTERVAL * (i + 1);
        let b = Bin(2 * i as u64);
        let at = t - Duration::from_millis(500);
        f.sched.handle_have(other, b, at);
        f.sched.consume(b, at, &f.swarm, &mut q);
        f.sched
            .handle_data(parent, b, at, None, true, true, at, Bin(0), &mut q);
        f.sched.run_push(t, &mut q);
        let reported = !reports(&mut f, asker, t).is_empty();
        assert_eq!(reported, t - now() <= push::REPORT_LEASE, "{i}");
    }
}

/// An adaptive seed's neighbours, with round trips of 10, 20, ... 60 ms
/// and ids 1..=6; the first holds stream 0.
fn report_seed() -> (Fixture, MockQueue, Vec<PeerKey>) {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    assert!(ask(&mut f, &mut q, peers[0], 0, now()));
    (f, q, peers)
}

/// `n` delays of `ms` milliseconds each.
fn delays(n: u64, ms: i64) -> Delays {
    let mut d = Delays::default();
    for _ in 0..n {
        d.sample(ms);
    }
    d
}

/// An entry about `parent` on stream 0: `hits` that came 30 ms after
/// signing, and `misses` from chunk `oldest` on, repaired 200 ms after.
fn entry(parent: &[u8], hits: u64, misses: u64, oldest: Bin) -> AnnounceEntry<'_> {
    AnnounceEntry {
        stream: 0,
        hits,
        late: 0,
        misses,
        oldest_miss: (misses > 0).then_some(oldest),
        hit_delays: delays(hits, 30),
        repairs: delays(misses, 200),
        parent,
    }
}

/// One check interval of an adaptive seed from `t`: unit `u` published at
/// `t`, the last chunk of each of its streams announced by each of `lags`
/// that long after; a push to each of `fed` written `wait` after it was
/// queued; and each of `reports` naming a parent on stream 0 with its
/// hits and misses ([`entry`]), the oldest the unit's chunk of stream 0,
/// with the reporter's first copies of the stream: those hits and repairs.
#[allow(clippy::too_many_arguments)]
fn report_check(
    f: &mut Fixture,
    q: &mut MockQueue,
    t: Time,
    u: u64,
    lags: &[(PeerKey, Duration)],
    fed: &[PeerKey],
    wait: Duration,
    reports: &[(PeerKey, &[u8], u64, u64)],
) -> Time {
    report_check_missing(f, q, t, u, lags, fed, wait, reports, None)
}

/// The last chunk of stream `s` in unit `u`, as [`report_check`] publishes
/// them.
fn unit_chunk(f: &Fixture, u: u64, s: u64) -> Bin {
    let unit = 1u64 << f.sched.s.signature_layer;
    let streams = u64::from(f.sched.s.stream_count);
    Bin(2 * (u * unit + unit - streams + s))
}

/// [`report_check`], with the reports' oldest misses at `oldest` if given.
#[allow(clippy::too_many_arguments)]
fn report_check_missing(
    f: &mut Fixture,
    q: &mut MockQueue,
    t: Time,
    u: u64,
    lags: &[(PeerKey, Duration)],
    fed: &[PeerKey],
    wait: Duration,
    reports: &[(PeerKey, &[u8], u64, u64)],
    oldest: Option<Bin>,
) -> Time {
    let next = t + push::seed::ALLOC_CHECK_INTERVAL;
    publish(f, t, next);
    let unit = 1u64 << f.sched.s.signature_layer;
    let streams = u64::from(f.sched.s.stream_count);
    let last = |s: u64| Bin(2 * (u * unit + unit - streams + s));
    for s in 0..streams {
        f.sched.s.set_bin_time(last(s), t);
        for &(p, lag) in lags {
            f.sched.handle_have(p, last(s), t + lag);
        }
    }
    for &p in fed {
        f.sched
            .note_push(p, last(0), t, PushFate::Written, t + wait);
    }
    for &(r, parent, hits, misses) in reports {
        let e = [entry(parent, hits, misses, oldest.unwrap_or(last(0)))];
        let mut first = e[0].hit_delays;
        first.add(e[0].repairs);
        let items = [AnnounceStream { stream: 0, first }];
        f.sched.handle_announce(
            r,
            Announce::with_streams(&e, &items).unwrap(),
            t + Duration::from_millis(500),
        );
    }
    f.sched.set_upload(push::UploadInfo {
        rate: 2_000_000,
        busy: 1.0,
        ..Default::default()
    });
    f.sched.run_push(next, q);
    next
}

fn neighbour(f: &Fixture, p: PeerKey, t: Time) -> crate::SeedNeighbour {
    let a = f.sched.seed_allocation(t).unwrap();
    a.neighbours.into_iter().find(|n| n.peer == p).unwrap()
}

#[test]
fn an_adaptive_seed_bars_a_holder_its_reporters_say_serves_nothing() {
    let (mut f, mut q, peers) = report_seed();
    let ms = Duration::from_millis;
    let lags = [(peers[0], ms(20)), (peers[2], ms(100)), (peers[3], ms(100))];
    let unserved = [(peers[2], &[1u8][..], 0, 10), (peers[3], &[1u8][..], 0, 10)];
    let mut t = now();
    // It asks every neighbour for reports.
    f.sched.run_push(t, &mut q);
    for &p in &peers {
        let asks = next_messages(&mut f, p, t);
        assert!(asks.contains(&Message::Announce(Announce::ASK)), "{asks:?}");
    }
    // Judged once it held its copy for the probation, and its pushes kept
    // up for three checks.
    for u in 1..3 {
        t = report_check(&mut f, &mut q, t, u, &lags, &peers[..1], ms(5), &unserved);
        assert_eq!(holders(&f), vec![peers[0]]);
    }
    let n = neighbour(&f, peers[0], t);
    assert_eq!((n.reporters, n.served), (2, Some(false)));
    t = report_check(&mut f, &mut q, t, 3, &lags, &peers[..1], ms(5), &unserved);
    assert!(holders(&f).is_empty());
    assert!(!subscribed(&f, peers[0], 0));
    assert!(neighbour(&f, peers[0], t).barred);
    let c = f.sched.seed_allocation(t).unwrap().counters;
    assert_eq!(c.unserved, 1);
    assert_eq!(c.reports.tallied, 6);

    // Reporters that saw it serve prove it.
    let (mut f, mut q, peers) = report_seed();
    let served = [(peers[2], &[1u8][..], 10, 0), (peers[3], &[1u8][..], 9, 1)];
    let mut t = now();
    for u in 1..6 {
        t = report_check(&mut f, &mut q, t, u, &lags, &peers[..1], ms(5), &served);
    }
    assert_eq!(holders(&f), vec![peers[0]]);
    let n = neighbour(&f, peers[0], t);
    assert_eq!((n.reporters, n.served), (2, Some(true)));
    assert_eq!(n.report_delay, Some(ms(30)));
}

#[test]
fn one_reporter_is_no_quorum() {
    let (mut f, mut q, peers) = report_seed();
    let ms = Duration::from_millis;
    let lags = [(peers[0], ms(20)), (peers[2], ms(100))];
    let unserved = [(peers[2], &[1u8][..], 0, 10)];
    let mut t = now();
    for u in 1..8 {
        t = report_check(&mut f, &mut q, t, u, &lags, &peers[..1], ms(5), &unserved);
    }
    assert_eq!(holders(&f), vec![peers[0]]);
    let n = neighbour(&f, peers[0], t);
    assert_eq!((n.reporters, n.served), (1, None));
}

#[test]
fn a_holder_the_seed_starves_is_not_blamed() {
    let (mut f, mut q, peers) = report_seed();
    let ms = Duration::from_millis;
    let lags = [(peers[0], ms(20)), (peers[2], ms(100)), (peers[3], ms(100))];
    let unserved = [(peers[2], &[1u8][..], 0, 10), (peers[3], &[1u8][..], 0, 10)];
    let mut t = now();
    // Every push to it waits past the overload limit.
    for u in 1..8 {
        t = report_check(&mut f, &mut q, t, u, &lags, &peers[..1], ms(600), &unserved);
    }
    assert_eq!(holders(&f), vec![peers[0]]);
    assert!(!neighbour(&f, peers[0], t).kept_up);
    // Once they keep up, the reports from before don't count: three more
    // checks.
    for u in 8..10 {
        t = report_check(&mut f, &mut q, t, u, &lags, &peers[..1], ms(5), &unserved);
        assert_eq!(holders(&f), vec![peers[0]]);
    }
    report_check(&mut f, &mut q, t, 10, &lags, &peers[..1], ms(5), &unserved);
    assert!(holders(&f).is_empty());
}

/// An adaptive seed of two copies, one held by peers[1], which cancels
/// stream 0: peers[0] takes it as a satellite from the chunk of stream 0 in
/// unit 1, at the time returned, with the tap on.
fn satellite_seed() -> (Fixture, MockQueue, Vec<PeerKey>, Time) {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    // an_adaptive_seeds_first_wave_takes_what_its_uplink_pays_for's two
    // copies.
    publish(&mut f, now(), now() + Duration::SECOND);
    let t = now() + Duration::SECOND;
    f.sched.set_upload(push::UploadInfo {
        rate: 2_000_000,
        busy: 1.0,
        ..Default::default()
    });
    for s in 0..4 {
        assert!(ask(&mut f, &mut q, peers[1], s, t));
    }
    f.sched.handle_stream_cancel(peers[1], 0, t).unwrap();
    let start = unit_chunk(&f, 1, 0);
    f.sched.s.tap.set(true);
    assert!(ask_from(&mut f, &mut q, peers[0], 0, start, t));
    (f, q, peers, t)
}

/// A satellite that relays nothing is barred on its children's misses from
/// the first chunk the seed pushed it, as a holder of a copy is.
#[test]
fn a_satellite_is_barred_on_misses_from_its_first_chunk() {
    let (mut f, mut q, peers, mut t) = satellite_seed();
    let ms = Duration::from_millis;
    let lags = [(peers[0], ms(20)), (peers[2], ms(100)), (peers[3], ms(100))];
    let unserved = [(peers[2], &[1u8][..], 0, 4), (peers[3], &[1u8][..], 0, 4)];
    let fed = [peers[0], peers[1]];
    // Misses from unit 1's chunk on.
    t = report_check(&mut f, &mut q, t, 1, &lags, &fed, ms(5), &unserved);
    for u in 2..4 {
        assert!(holders(&f).contains(&peers[0]));
        t = report_check(&mut f, &mut q, t, u, &lags, &fed, ms(5), &[]);
    }
    assert!(neighbour(&f, peers[0], t).barred);
}

/// A satellite that takes a free copy keeps the record of the seed's pushes
/// to it: it was owed them, so what its children missed while they didn't
/// keep up is the seed's doing, and their reports of it don't count.
#[test]
fn a_satellite_that_takes_a_copy_keeps_its_pushes_record() {
    let (mut f, mut q, peers, t) = satellite_seed();
    let ms = Duration::from_millis;
    // The seed's pushes to it wait past the overload limit at a check, and
    // those to peers[1] don't: the copies stay.
    let lags = [(peers[0], ms(20)), (peers[2], ms(100)), (peers[3], ms(100))];
    push_to(&mut f, peers[1], t, t + ms(5), Some(ms(20)));
    let mut t = report_check(&mut f, &mut q, t, 1, &lags, &peers[..1], ms(600), &[]);
    assert!(!neighbour(&f, peers[0], t).kept_up);
    // It asks for a stream no one spilled and takes the free copy.
    assert!(ask(&mut f, &mut q, peers[0], 1, t));
    let joined: Vec<_> = tapped(&mut f)
        .into_iter()
        .filter(|e| matches!(e.kind, TapKind::HolderJoined { .. }))
        .map(|e| (e.peer, e.kind))
        .collect();
    let joined_as = |satellite| (Some(peers[0]), TapKind::HolderJoined { satellite });
    assert_eq!(joined, vec![joined_as(true), joined_as(false)]);
    assert!(!neighbour(&f, peers[0], t).kept_up);
    // Its children report the misses, and nothing more once they pruned
    // it: they are forgotten, and it keeps its copy past its probation.
    let unserved = [(peers[2], &[1u8][..], 0, 4), (peers[3], &[1u8][..], 0, 4)];
    t = report_check(&mut f, &mut q, t, 2, &lags, &peers[..1], ms(5), &unserved);
    for u in 3..6 {
        t = report_check(&mut f, &mut q, t, u, &lags, &peers[..1], ms(5), &[]);
    }
    let n = neighbour(&f, peers[0], t);
    assert!(n.kept_up && n.holder && !n.barred);
}

/// A holder that relays nothing loses its children within a second or two:
/// each prunes it and backs off for longer than its probation. What they
/// reported at its first check, the checks before it joined counting as
/// kept, still bars it once the probation is over.
#[test]
fn reports_from_a_new_holders_first_check_count() {
    let (mut f, mut q, peers) = report_seed();
    let ms = Duration::from_millis;
    let lags = [(peers[0], ms(20)), (peers[2], ms(100)), (peers[3], ms(100))];
    let unserved = [(peers[2], &[1u8][..], 0, 4), (peers[3], &[1u8][..], 0, 4)];
    let mut t = now();
    assert!(neighbour(&f, peers[0], t).kept_up);
    t = report_check(&mut f, &mut q, t, 1, &lags, &peers[..1], ms(5), &unserved);
    // Its children pruned it: they report nothing more.
    for u in 2..4 {
        assert_eq!(holders(&f), vec![peers[0]]);
        t = report_check(&mut f, &mut q, t, u, &lags, &peers[..1], ms(5), &[]);
    }
    assert!(holders(&f).is_empty());
    assert!(neighbour(&f, peers[0], t).barred);
}

/// A holder of stream 0 from `start` on (the chunk of the unit it names),
/// asking again from `again` if given, whose two children report 4 misses
/// at its first check, the oldest of unit `oldest`'s, and nothing more:
/// whether it is barred at its third.
fn barred_for_misses(start: u64, again: Option<u64>, oldest: u64) -> bool {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    let ms = Duration::from_millis;
    let chunk = |f: &Fixture, u: u64| unit_chunk(f, u, 0);
    let b = chunk(&f, start);
    assert!(ask_from(&mut f, &mut q, peers[0], 0, b, now()));
    if let Some(u) = again {
        let b = chunk(&f, u);
        assert!(ask_from(&mut f, &mut q, peers[0], 0, b, now() + ms(10)));
    }
    let lags = [(peers[0], ms(20)), (peers[2], ms(100)), (peers[3], ms(100))];
    let unserved = [(peers[2], &[1u8][..], 0, 4), (peers[3], &[1u8][..], 0, 4)];
    let oldest = Some(chunk(&f, oldest));
    let mut t = report_check_missing(
        &mut f,
        &mut q,
        now(),
        1,
        &lags,
        &peers[..1],
        ms(5),
        &unserved,
        oldest,
    );
    for u in 2..4 {
        assert_eq!(holders(&f), vec![peers[0]]);
        t = report_check(&mut f, &mut q, t, u, &lags, &peers[..1], ms(5), &[]);
    }
    let barred = neighbour(&f, peers[0], t).barred;
    assert_eq!(holders(&f).is_empty(), barred);
    barred
}

/// A new holder's children report misses of chunks from before the seed
/// pushed it the stream, another parent's: they don't count, and it keeps
/// its copy.
#[test]
fn misses_from_before_a_holders_tenure_dont_count() {
    assert!(!barred_for_misses(1, None, 0));
}

/// Misses from the first chunk the seed pushed a holder on count: one that
/// relays nothing is barred by them.
#[test]
fn misses_from_a_holders_first_chunk_count() {
    assert!(barred_for_misses(1, None, 1));
    assert!(barred_for_misses(1, None, 2));
}

/// A holder that asks again from a newer chunk keeps the start of its
/// tenure: its children's misses of the chunks between count.
#[test]
fn a_repeat_request_moves_no_tenure_start() {
    assert!(barred_for_misses(0, Some(2), 1));
}

/// One that cancelled the stream and takes it again starts it over at the
/// first chunk of its new subscription, as one that left and holds again
/// does: its children's misses of the chunks between, which another parent
/// owed them, don't count, and those from that chunk on do.
#[test]
fn a_tenure_starts_over_at_each_take() {
    // Whether it is barred, having rejoined or not, for misses from the
    // chunks between or from its new first chunk.
    let run = |rejoin: bool, between: bool| {
        let (mut f, mut q, peers) = adaptive_seed_with_rtts();
        let ms = Duration::from_millis;
        let chunk = |f: &Fixture, u: u64| unit_chunk(f, u, 0);
        let b = chunk(&f, 0);
        assert!(ask_from(&mut f, &mut q, peers[0], 0, b, now()));
        f.sched
            .handle_stream_cancel(peers[0], 0, now() + ms(5))
            .unwrap();
        let mut t = now();
        let mut u = 1;
        if rejoin {
            // Holding nothing past the grace, it leaves.
            while !holders(&f).is_empty() {
                t = report_check(&mut f, &mut q, t, u, &[], &[], ms(5), &[]);
                u += 1;
            }
        }
        let b = chunk(&f, u + 1);
        assert!(ask_from(&mut f, &mut q, peers[0], 0, b, t + ms(10)));
        assert_eq!(holders(&f), vec![peers[0]]);
        let lags = [(peers[0], ms(20)), (peers[2], ms(100)), (peers[3], ms(100))];
        let unserved = [(peers[2], &[1u8][..], 0, 4), (peers[3], &[1u8][..], 0, 4)];
        let oldest = Some(chunk(&f, if between { u } else { u + 1 }));
        t = report_check_missing(
            &mut f,
            &mut q,
            t,
            u,
            &lags,
            &peers[..1],
            ms(5),
            &unserved,
            oldest,
        );
        // Judged past its probation.
        for u in u + 1..u + 4 {
            t = report_check(&mut f, &mut q, t, u, &lags, &peers[..1], ms(5), &[]);
        }
        neighbour(&f, peers[0], t).barred
    };
    for rejoin in [false, true] {
        assert!(!run(rejoin, true), "rejoin {rejoin}");
        assert!(run(rejoin, false), "rejoin {rejoin}");
    }
}

/// The seed's checks on entries from `holder`, `near`, `far` and `silent`
/// (who announces nothing) about the holder of stream 0 and others, with
/// every delay the reporters give `shift` milliseconds off: their
/// clocks' offset from the seed's.
fn rule_out(shift: i64) {
    const IDS: [[u8; 1]; 6] = [[1], [2], [3], [4], [5], [6]];
    let (mut f, mut q, peers) = report_seed();
    let ms = Duration::from_millis;
    let (holder, near, far, silent) = (peers[0], peers[2], peers[3], peers[5]);
    let lags = [(holder, ms(200)), (near, ms(50)), (far, ms(210))];
    let t = report_check(&mut f, &mut q, now(), 1, &lags, &[holder], ms(5), &[]);
    let at = |n: u64, ms: i64| delays(n, ms + shift);
    // `parent`'s hits on stream 0 and the repairs of its misses, in ms.
    let entry =
        |parent: &'static [u8], (hits, h): (u64, i64), (misses, m): (u64, i64)| AnnounceEntry {
            stream: 0,
            hits,
            late: 0,
            misses,
            oldest_miss: (misses > 0).then_some(Bin(0)),
            hit_delays: at(hits, h),
            repairs: at(misses, m),
            parent,
        };
    let send = |f: &mut Fixture, from: PeerKey, e: AnnounceEntry<'_>| {
        f.sched
            .handle_announce(from, Announce::new(&[e]).unwrap(), t)
    };
    // What the reporters' first copies of stream 0 took.
    let first = |f: &mut Fixture, from: PeerKey, n: u64, ms: i64| {
        let items = [AnnounceStream {
            stream: 0,
            first: at(n, ms),
        }];
        f.sched
            .handle_announce(from, Announce::with_streams(&[], &items).unwrap(), t)
    };
    assert!(first(&mut f, near, 10, 50));
    assert!(first(&mut f, far, 10, 250));
    let ids: Vec<&'static [u8]> = IDS.iter().map(|x| &x[..]).collect();
    // The holder takes stream 0 from the seed: its own report on it, and
    // a report naming a parent that doesn't take it from the seed, count
    // for nothing.
    assert!(send(&mut f, holder, entry(ids[2], (5, 200), (0, 0))));
    assert!(send(&mut f, far, entry(ids[4], (5, 210), (0, 0))));
    // Nor does one from a neighbour that announces nothing.
    assert!(send(&mut f, silent, entry(ids[0], (5, 200), (0, 0))));
    // `near` has most of stream 0 well before the holder's pushes reach
    // it.
    assert!(send(&mut f, near, entry(ids[0], (5, 200), (0, 0))));
    // `far` reports misses whose repairs came no later than its hits.
    assert!(send(&mut f, far, entry(ids[0], (2, 210), (5, 230))));
    // ... and its hits count.
    assert!(send(&mut f, far, entry(ids[0], (5, 210), (0, 0))));
    // A parent the seed doesn't know.
    assert!(send(&mut f, far, entry(&[99], (5, 210), (0, 0))));
    // A report about its sender is invalid, and so is one past the
    // stream count.
    assert!(!send(&mut f, far, entry(ids[3], (5, 210), (0, 0))));
    assert!(!send(
        &mut f,
        far,
        AnnounceEntry {
            stream: 4,
            ..entry(ids[0], (5, 210), (0, 0))
        }
    ));
    let c = f.sched.seed_allocation(t).unwrap().counters.reports;
    assert_eq!(
        c,
        crate::ReportCounters {
            tallied: 1,
            unknown: 1,
            invalid: 2,
            reporter_fed: 1,
            subject_unfed: 1,
            reporter_silent: 1,
            too_early: 1,
            misses_unseen: 1,
        },
        "{shift} ms"
    );
    assert_eq!(neighbour(&f, far, t).reports.tallied, 1);
    // Misses repaired past the deadline count, and so do misses without
    // hits to hold them against: a holder that pushed nothing.
    assert!(send(&mut f, far, entry(ids[0], (2, 210), (5, 400))));
    assert!(send(&mut f, near, entry(ids[0], (0, 0), (5, 230))));
    let c = f.sched.seed_allocation(t).unwrap().counters.reports;
    assert_eq!((c.tallied, c.misses_unseen), (3, 1), "{shift} ms");
    // The seed's view: each reporter's first copies by its own clock.
    let lag = |p| neighbour(&f, p, t).lags[0];
    assert_eq!(lag(far), Some(ms(250 + shift)));
    assert_eq!(lag(holder), None);
    // An item past the stream count is invalid too.
    let bad_item = [AnnounceStream {
        stream: 4,
        first: at(1, 50),
    }];
    let a = Announce::with_streams(&[], &bad_item).unwrap();
    assert!(!f.sched.handle_announce(far, a, t));
    // Past the per-check entry and item limits, entries and items are
    // ignored, and the entries count as invalid: `near` sent two entries
    // before these.
    let before = f.sched.seed_allocation(t).unwrap().counters.reports;
    let n = push::seed::report_entry_limit(f.sched.s.stream_count) as usize;
    let many = vec![entry(ids[0], (0, 0), (5, 230)); n];
    assert!(
        f.sched
            .handle_announce(near, Announce::new(&many).unwrap(), t)
    );
    let c = f.sched.seed_allocation(t).unwrap().counters.reports;
    assert_eq!(c.invalid, before.invalid + 2);
    assert_eq!(c.tallied, before.tallied + n as u64 - 2);
    // Past the limit, so is a report about its sender or past the count.
    let past = AnnounceEntry {
        stream: 4,
        ..entry(ids[0], (5, 200), (0, 0))
    };
    for e in [entry(ids[2], (5, 200), (0, 0)), past] {
        assert!(send(&mut f, near, e));
    }
    let c = f.sched.seed_allocation(t).unwrap().counters.reports;
    assert_eq!(c.invalid, before.invalid + 4);
    assert_eq!(c.tallied, before.tallied + n as u64 - 2);
    let items: Vec<AnnounceStream> = (0..4)
        .map(|stream| AnnounceStream {
            stream,
            first: at(1, 50),
        })
        .collect();
    let limit = push::seed::report_stream_limit(f.sched.s.stream_count);
    // `near` sent an item before these, so the last of them is past the
    // limit; so is an item past the stream count then.
    for k in 1..=limit / 4 {
        let a = Announce::with_streams(&[], &items).unwrap();
        assert!(f.sched.handle_announce(near, a, t), "{k}");
    }
    let a = Announce::with_streams(&[], &bad_item).unwrap();
    assert!(f.sched.handle_announce(near, a, t));
}

#[test]
fn reports_the_seeds_observations_rule_out_count_for_nothing() {
    rule_out(0);
}

#[test]
fn report_rules_read_each_reporter_by_its_own_clock() {
    rule_out(5_000);
    rule_out(-5_000);
}

/// A joiner whose read offset is at chunk 512 (1 KiB chunks, a 1024 chunk
/// window): it holds chunks 512..520, its peer announces chunks 0..520,
/// and a backlog of chunks 384..512 is open.
fn rewound(options: SwarmOptions) -> (Fixture, MockQueue, PeerKey) {
    let mut f = fixture(SwarmOptions {
        live_window: 1 << 10,
        integrity: crate::integrity::VerifierOptions {
            protection_method: ProtectionMethod::NONE,
            ..Default::default()
        },
        ..options
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    for o in 512..520u64 {
        f.swarm.publish(Bin(2 * o), &[o as u8; 1024]).unwrap();
    }
    f.swarm.set_offset(Bin(2 * 519));
    f.sched.s.first_chunk_set = true;
    f.sched.s.request_bins.fill_before(Bin(2 * 519));
    drain(&mut f, &mut q);
    assert_eq!(f.swarm.store().tail(), Bin(2 * 512));
    assert!(f.sched.handle_have(p, Bin::new(9, 0), now()));
    assert!(f.sched.handle_have(p, Bin::new(3, 64), now()));
    assert!(f.sched.backlog_servable(Bin(2 * 384), Bin(2 * 512), now()));
    f.swarm.open_backlog(Bin(2 * 384)).unwrap();
    f.sched.open_backlog(Bin(2 * 384), Bin(2 * 512), &mut q);
    (f, q, p)
}

/// A joiner reads from its newest run of chunks on: a peer's request for a
/// chunk it announced before that run is answered all the same.
#[test]
fn a_joiner_answers_for_chunks_before_its_read_offset() {
    let mut f = fixture(SwarmOptions {
        live_window: 1 << 10,
        integrity: crate::integrity::VerifierOptions {
            protection_method: ProtectionMethod::NONE,
            ..Default::default()
        },
        ..pull()
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    for o in [100].into_iter().chain(512..520u64) {
        f.swarm.publish(Bin(2 * o), &[o as u8; 1024]).unwrap();
    }
    drain(&mut f, &mut q);
    assert!(f.sched.s.have_bins.filled_at(Bin(2 * 100)));
    f.sched.run(now(), &mut f.swarm, &mut q);
    assert!(f.sched.s.first_chunk_set);
    assert_eq!(f.swarm.store().tail(), Bin(2 * 512));

    assert!(f.sched.handle_request(
        p,
        Bin(2 * 100),
        f.swarm.store().window_start(),
        now(),
        &mut q
    ));
    let mut buf = vec![0u8; 4096];
    let mut cw = MeteredWriter::new(&mut buf, 1);
    let pri = f.sched.s.answer_priority();
    let r = f.sched.write_data(
        p,
        Bin(2 * 100),
        now(),
        pri,
        now(),
        &f.swarm,
        &mut cw,
        true,
        &mut q,
    );
    assert_eq!(r, Ok(Bin(2 * 100)));
    assert!(f.sched.s.sent_bins.filled_at(Bin(2 * 100)));
}

/// A joiner whose first chunk came from a neighbour that reads from later
/// on: the chunks after it never come, so after [`FIRST_GAP_WAIT`] its read
/// position moves on to the newest run it stored, and only the first wait
/// counts.
#[test]
fn a_first_read_position_no_neighbour_continues_moves_on() {
    let mut f = fixture(SwarmOptions {
        live_window: 1 << 10,
        integrity: crate::integrity::VerifierOptions {
            protection_method: ProtectionMethod::NONE,
            ..Default::default()
        },
        ..pull()
    });
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.swarm.publish(Bin(2 * 7), &[7; 1024]).unwrap();
    drain(&mut f, &mut q);
    f.sched.run(now(), &mut f.swarm, &mut q);
    assert_eq!(f.swarm.store().tail(), Bin(2 * 7));
    assert!(f.sched.handle_have(p, Bin::new(3, 2), now()));
    for o in 16..24u64 {
        f.swarm.publish(Bin(2 * o), &[o as u8; 1024]).unwrap();
    }
    drain(&mut f, &mut q);

    let wait = now() + FIRST_GAP_WAIT;
    f.sched
        .run(wait - Duration::MILLISECOND, &mut f.swarm, &mut q);
    assert_eq!(f.swarm.store().tail(), Bin(2 * 7), "it waits");
    f.sched.run(wait, &mut f.swarm, &mut q);
    assert_eq!(f.swarm.store().tail(), Bin(2 * 16));
    assert_eq!(f.swarm.store().next(), Bin(2 * 24));
    assert!(f.sched.s.request_bins.filled_at(Bin(2 * 8)));

    // Waiting at the live edge with nothing newer stored moves nothing.
    f.sched.run(wait + FIRST_GAP_WAIT * 2, &mut f.swarm, &mut q);
    assert_eq!(f.swarm.store().tail(), Bin(2 * 16));
}

/// A first gap that fills in time leaves the read position where it was,
/// and later gaps never move it.
#[test]
fn a_first_gap_that_fills_settles_the_read_position() {
    let mut f = fixture(SwarmOptions {
        live_window: 1 << 10,
        integrity: crate::integrity::VerifierOptions {
            protection_method: ProtectionMethod::NONE,
            ..Default::default()
        },
        ..pull()
    });
    let mut q = MockQueue::default();
    ready_channel(&mut f, &mut q);
    f.swarm.publish(Bin(2 * 7), &[7; 1024]).unwrap();
    drain(&mut f, &mut q);
    f.sched.run(now(), &mut f.swarm, &mut q);
    for o in [8, 16] {
        f.swarm.publish(Bin(2 * o), &[o as u8; 1024]).unwrap();
    }
    drain(&mut f, &mut q);
    f.sched.run(now() + Duration::SECOND, &mut f.swarm, &mut q);
    f.sched
        .run(now() + FIRST_GAP_WAIT * 3, &mut f.swarm, &mut q);
    assert_eq!(f.swarm.store().tail(), Bin(2 * 7));
}

/// Hands the swarm's published chunks to the scheduler.
fn drain(f: &mut Fixture, q: &mut MockQueue) {
    while let Some(e) = f.swarm.poll_event() {
        if let crate::SwarmEvent::Published(b) = e {
            f.sched.consume(b, now(), &f.swarm, q);
        }
    }
}

// --- data-less chunks ---------------------------------------------------------

/// Hands the swarm's queued chunks to the scheduler, as the runner does.
fn drain_published(f: &mut Fixture, q: &mut MockQueue, t: Time) {
    while let Some(e) = f.swarm.poll_event() {
        if let crate::SwarmEvent::Published(b) = e {
            f.sched.consume(b, t, &f.swarm, q);
        }
    }
}

/// Live chunks are requested first; the room they leave goes to the
/// backlog's oldest group, and nothing below it.
#[test]
fn a_backlog_takes_the_room_live_requests_leave() {
    let (mut f, _, p) = rewound(pull());
    // the peer announces 8 more live chunks; the window allows 32 requests
    assert!(f.sched.handle_have(p, Bin::new(3, 65), now()));
    let requests = requests_at(&mut f, p, now());
    assert_eq!(requests.len(), 32, "{requests:?}");
    let (live, backlog) = requests.split_at(8);
    assert!(live.iter().all(|b| (520..528).contains(&b.base_offset())));
    assert!(
        backlog
            .iter()
            .all(|b| (384..384 + REQUEST_GROUP).contains(&b.base_offset())),
        "{backlog:?}"
    );

    // no backlog: nothing before the live chunks is asked for
    let (mut f, _, p) = rewound(pull());
    let s = &mut f.sched;
    s.close_backlog(&mut f.swarm);
    assert!(s.handle_have(p, Bin::new(3, 65), now()));
    s.s.request_bins.reset(Bin(2 * 400));
    let requests = requests_at(&mut f, p, now());
    assert!(
        requests.iter().all(|b| b.base_offset() >= 520),
        "{requests:?}"
    );
}

/// A backlog's chunks go to no HAVE, push or new channel, and a live
/// chunk's HAVE leaves them out; the store becomes whole and the backlog
/// ends.
#[test]
fn backlog_chunks_are_never_announced_or_pushed() {
    let (mut f, mut q, p) = rewound(pull());
    let sub = f.peers[1];
    f.sched.add_channel(sub, &[2], now(), &mut q);
    f.sched.handle_handshake(sub, 1 << 10);
    f.sched.channels.get_mut(&sub).unwrap().have_bins = Map::new();
    f.sched.s.streams[0].add_subscriber(sub, Bin(0), false, now());
    q.pushed.clear();
    for o in 384..512u64 {
        f.swarm.publish(Bin(2 * o), &[o as u8; 1024]).unwrap();
    }
    drain(&mut f, &mut q);
    assert!(q.pushed.is_empty(), "{:?}", q.pushed);
    let c = &f.sched.channels[&sub];
    assert!(c.have_bins.is_empty(), "{:?}", c.have_bins.debug_string());
    assert_eq!(f.swarm.store().tail(), Bin(2 * 384));
    assert!(!f.sched.s.backlog.unwrap().pending);

    // a live chunk whose cover spans the backlog
    for o in 520..1024u64 {
        f.swarm.publish(Bin(2 * o), &[o as u8; 1024]).unwrap();
    }
    drain(&mut f, &mut q);
    let c = &f.sched.channels[&sub];
    assert!(c.have_bins.filled_at(Bin::new(9, 1)));
    assert!(c.have_bins.empty_at(Bin::new(7, 3)), "chunks 384..512");
    assert_eq!(q.pushed.len(), 1024 - 520);
    // a new channel and a restart announce no backlog chunk either
    let late = f.peers[2];
    f.sched.add_channel(late, &[3], now(), &mut q);
    assert!(f.sched.channels[&late].have_bins.empty_at(Bin::new(7, 3)));
    assert!(f.sched.channels[&late].have_bins.filled_at(Bin(2 * 520)));
    f.sched.channels.get_mut(&sub).unwrap().have_bins = Map::new();
    f.sched.handle_restart(sub);
    assert!(f.sched.channels[&sub].have_bins.empty_at(Bin::new(7, 3)));
    let _ = p;
}

/// A backlog whose holder goes, or that left every holder's window, ends
/// at the next tick: the store's backlog closes.
#[test]
fn a_backlog_no_one_can_serve_ends() {
    let (mut f, mut q, p) = rewound(pull());
    f.sched.run(now(), &mut f.swarm, &mut q);
    assert!(f.swarm.store().backlog().is_some());
    f.sched.close_channel(p, &f.swarm, now(), &mut q);
    f.sched.run(now(), &mut f.swarm, &mut q);
    assert_eq!(f.swarm.store().backlog(), None);
    assert!(!f.sched.s.backlog.unwrap().pending);
}

/// GC keeps a pending backlog's request times, so its answers count as
/// answers.
#[test]
fn gc_keeps_a_backlogs_request_times() {
    let (mut f, _, p) = rewound(pull());
    let requests = requests_at(&mut f, p, now());
    assert!(requests.iter().any(|b| b.base_offset() < 512));
    let before = f.sched.channels[&p].request_times.size();
    f.sched.gc(&f.swarm, now());
    assert_eq!(f.sched.channels[&p].request_times.size(), before);
}

/// A backlog opened again after one ended asks only from its own start,
/// where the store takes chunks.
#[test]
fn a_reopened_backlog_asks_only_from_its_start() {
    let (mut f, mut q, p) = rewound(pull());
    f.sched.close_backlog(&mut f.swarm);
    f.swarm.open_backlog(Bin(2 * 448)).unwrap();
    f.sched.open_backlog(Bin(2 * 448), Bin(2 * 512), &mut q);
    assert_eq!(
        f.swarm.store().backlog(),
        Some((Bin(2 * 448), Bin(2 * 512)))
    );
    let requests = requests_at(&mut f, p, now());
    assert!(!requests.is_empty());
    assert!(
        requests
            .iter()
            .all(|b| (448..512).contains(&b.base_offset())),
        "{requests:?}"
    );
}

/// A unit signed early ends in data-less chunks: the scheduler holds and
/// marks them, but pushes and announces only the chunks with data, refuses
/// a request for data-less chunks alone, and answers a wider one with its
/// chunks of data.
#[test]
fn dataless_chunks_are_held_but_never_pushed_announced_or_sent() {
    let options = SwarmOptions {
        chunks_per_signature: 8,
        ..eight_streams()
    };
    let (mut w, swarm) = crate::Writer::new(
        crate::WriterOptions {
            swarm_options: options,
            key: strims_crypto::key_from_seed(&[6; 32]),
        },
        now(),
    )
    .unwrap();
    let mut f = fixture_with(swarm);
    let mut q = MockQueue::default();
    while f.swarm.poll_event().is_some() {}
    let p = ready_channel(&mut f, &mut q);
    for stream in 0..8 {
        f.sched
            .handle_stream_request(p, stream, Bin(0), Bin(0), now(), &mut q)
            .unwrap();
    }
    next_messages(&mut f, p, now());
    q.pushed.clear();

    // a chunk and a half, signed early: chunks 0-1 with data, 2-7 data-less
    w.write(&mut f.swarm, now(), &[7; 1536]).unwrap();
    assert_eq!(w.flush(&mut f.swarm, now()), Ok(8 * 1024));
    drain_published(&mut f, &mut q, now());
    let unit = Bin::new(3, 0);
    assert!(f.sched.s.have_bins.filled_at(unit));
    assert!(f.sched.s.request_bins.filled_at(unit));
    assert_eq!(f.sched.s.have_bin_max, Bin(14));
    let pushed: Vec<Bin> = q.pushed.iter().map(|&(_, b, _)| b).collect();
    assert_eq!(pushed, vec![Bin(0), Bin(2)]);
    let haves: Vec<Bin> = next_messages(&mut f, p, now())
        .into_iter()
        .filter_map(|m| match m {
            Message::Have(h) => Some(h.bin),
            _ => None,
        })
        .collect();
    assert_eq!(haves, vec![Bin(1)]);

    // requests: data-less chunks alone are refused, a wider bin is sent in
    // parts whose data-less ones are dropped
    q.pushed.clear();
    assert!(
        !f.sched
            .handle_request(p, Bin(4), f.swarm.store().window_start(), now(), &mut q)
    );
    assert!(!f.sched.handle_request(
        p,
        Bin::new(2, 1),
        f.swarm.store().window_start(),
        now(),
        &mut q
    ));
    assert!(q.pushed.is_empty());
    assert!(
        f.sched
            .handle_request(p, unit, f.swarm.store().window_start(), now(), &mut q)
    );
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let sent = written(
        |cw| {
            let r = sched.write_data(
                p,
                unit,
                now(),
                PeerPriority::Low,
                now(),
                swarm,
                cw,
                true,
                &mut q,
            );
            assert_eq!(r, Ok(Bin(1)));
        },
        cfg,
    );
    let data: Vec<Bin> = sent
        .iter()
        .filter_map(|m| match m {
            Message::Data(d) => Some(d.bin),
            _ => None,
        })
        .collect();
    assert_eq!(data, vec![Bin(1)]);
    let front: Vec<Bin> = q.pushed_front.iter().map(|&(_, b, _)| b).collect();
    assert_eq!(front, vec![Bin::new(2, 1), Bin::new(1, 1)]);
    for b in front {
        let (sched, swarm) = (&mut f.sched, &f.swarm);
        let sent = written(
            |cw| {
                let r = sched.write_data(
                    p,
                    b,
                    now(),
                    PeerPriority::Low,
                    now(),
                    swarm,
                    cw,
                    true,
                    &mut q,
                );
                assert_eq!(r, Err(WriteDataError::Dropped));
            },
            cfg,
        );
        assert!(sent.is_empty(), "{sent:?}");
    }
}

#[test]
fn lone_haves_wait_the_hold_at_a_non_seed() {
    let hold = Duration::from_millis(20);
    let since = Time::from_unix_millis(1_000);
    let at = |ms| since + Duration::from_millis(ms);
    // Held at first, then they go alone.
    assert!(!haves_go_alone(false, false, since, at(5), hold));
    assert!(haves_go_alone(false, false, since, at(20), hold));
    // A seed's, an eager channel's and those without a hold never wait.
    assert!(haves_go_alone(true, false, since, at(5), hold));
    assert!(haves_go_alone(false, true, since, at(5), hold));
    assert!(haves_go_alone(false, false, since, at(5), Duration::ZERO));
}

#[test]
fn lone_haves_to_the_seed_that_asked_for_reports_wait_the_hold() {
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    // Past the channel's eager start, the seed asks for our reports.
    let t = now() + EAGER_HAVES_AFTER_OPEN + Duration::SECOND;
    assert!(f.sched.handle_announce(p, Announce::ASK, t));
    let cfg = f.swarm.reader_config();
    let haves = |f: &mut Fixture, t: Time| {
        let (sched, swarm) = (&mut f.sched, &f.swarm);
        written(|cw| sched.write(p, t, swarm, cw, false).unwrap(), cfg)
            .iter()
            .filter(|m| matches!(m, Message::Have(_)))
            .count()
    };
    // The first write's handshake and ping go.
    haves(&mut f, t);
    f.sched.consume(Bin(0), t, &f.swarm, &mut q);
    assert_eq!(haves(&mut f, t), 0);
    let hold = HAVE_HOLD;
    assert_eq!(f.sched.haves_held(p, t), Some(t + hold));
    assert_eq!(haves(&mut f, t + hold), 1);
}

// --- HAVE pace ---------------------------------------------------------------

/// The HAVEs and HAVE_PACEs `peer`'s channel writes next; `ride`: the frame
/// carries something else to it.
fn haves_and_paces(
    f: &mut Fixture,
    peer: PeerKey,
    t: Time,
    ride: bool,
) -> (usize, Vec<codec::HavePace>) {
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let m = written(|cw| sched.write(peer, t, swarm, cw, ride).unwrap(), cfg);
    let haves = m.iter().filter(|m| matches!(m, Message::Have(_))).count();
    let paces = m
        .iter()
        .filter_map(|m| match m {
            Message::HavePace(p) => Some(*p),
            _ => None,
        })
        .collect();
    (haves, paces)
}

/// A hybrid viewer with one channel past its eager start, whose peer
/// asked lazy HAVEs of us; the time and the peer.
fn lazy_viewer(q: &mut MockQueue) -> (Fixture, Time, PeerKey) {
    let mut f = fixture(hybrid(1));
    let p = ready_channel(&mut f, q);
    f.sched.handle_have_pace(p, codec::HavePace::Lazy);
    let t = now() + EAGER_HAVES_AFTER_OPEN + Duration::SECOND;
    // The first write's handshake and ping go.
    haves_and_paces(&mut f, p, t, false);
    (f, t, p)
}

#[test]
fn a_lazy_channels_lone_haves_wait_the_lazy_hold_and_the_tick_too() {
    let mut q = MockQueue::default();
    let (mut f, t, p) = lazy_viewer(&mut q);
    f.sched.consume(Bin(0), t, &f.swarm, &mut q);
    assert_eq!(f.sched.haves_held(p, t), Some(t + HAVE_LAZY_HOLD));
    assert_eq!(haves_and_paces(&mut f, p, t + HAVE_HOLD, false).0, 0);
    // The tick leaves them held ...
    let tick = t + Duration::from_millis(100);
    f.sched.run(tick, &mut f.swarm, &mut q);
    assert!(!f.sched.channels[&p].haves_due);
    assert_eq!(haves_and_paces(&mut f, p, tick, false).0, 0);
    // ... until the first waited the lazy hold, at a tick or a write.
    f.sched.run(t + HAVE_LAZY_HOLD, &mut f.swarm, &mut q);
    assert!(f.sched.channels[&p].haves_due);
    assert_eq!(haves_and_paces(&mut f, p, t + HAVE_LAZY_HOLD, false).0, 1);
    let t = t + Duration::SECOND;
    f.sched.consume(Bin(2), t, &f.swarm, &mut q);
    assert_eq!(haves_and_paces(&mut f, p, t + HAVE_LAZY_HOLD, false).0, 1);
    // A prompt peer's wait the prompt hold.
    f.sched.handle_have_pace(p, codec::HavePace::Prompt);
    let t = t + Duration::SECOND;
    f.sched.consume(Bin(4), t, &f.swarm, &mut q);
    assert_eq!(f.sched.haves_held(p, t), Some(t + HAVE_HOLD));
    f.sched
        .run(t + Duration::from_millis(10), &mut f.swarm, &mut q);
    assert!(f.sched.channels[&p].haves_due);
}

#[test]
fn a_lazy_channels_haves_ride_a_request_or_a_push_at_once() {
    let mut q = MockQueue::default();
    let (mut f, t, p) = lazy_viewer(&mut q);
    f.sched.s.first_chunk_set = true;
    // A frame with data after it (a push) carries them.
    f.sched.consume(Bin(0), t, &f.swarm, &mut q);
    assert_eq!(haves_and_paces(&mut f, p, t, true).0, 1);
    // So does one with a request: the peer offers a chunk we lack.
    f.sched.consume(Bin(2), t, &f.swarm, &mut q);
    assert!(f.sched.handle_have(p, Bin(8), t));
    let cfg = f.swarm.reader_config();
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let m = written(|cw| sched.write(p, t, swarm, cw, false).unwrap(), cfg);
    assert!(m.iter().any(|m| matches!(m, Message::Request(_))), "{m:?}");
    assert!(m.iter().any(|m| matches!(m, Message::Have(_))), "{m:?}");
}

#[test]
fn eager_windows_override_a_lazy_pace() {
    let mut f = fixture(hybrid(1));
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.handle_have_pace(p, codec::HavePace::Lazy);
    // The first write's handshake and ping go; then a new channel's HAVEs
    // go at once ...
    haves_and_paces(&mut f, p, now(), false);
    let t = now() + Duration::from_millis(1);
    f.sched.consume(Bin(0), t, &f.swarm, &mut q);
    assert_eq!(haves_and_paces(&mut f, p, t, false).0, 1);
    f.sched.consume(Bin(2), t, &f.swarm, &mut q);
    f.sched.run(t, &mut f.swarm, &mut q);
    assert!(f.sched.channels[&p].haves_due);
    // ... and so do a recent requester's.
    let t = now() + EAGER_HAVES_AFTER_OPEN + Duration::SECOND;
    haves_and_paces(&mut f, p, t, false);
    f.sched.consume(Bin(4), t, &f.swarm, &mut q);
    assert_eq!(haves_and_paces(&mut f, p, t, false).0, 0);
    assert!(
        f.sched
            .handle_request(p, Bin(0), f.swarm.store().window_start(), t, &mut q)
    );
    f.sched.consume(Bin(6), t, &f.swarm, &mut q);
    assert_eq!(haves_and_paces(&mut f, p, t, false).0, 1);
}

#[test]
fn a_seeds_haves_stay_eager_to_a_lazy_peer() {
    let mut f = fixture(seed_hybrid(1));
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    f.sched.handle_have_pace(p, codec::HavePace::Lazy);
    let t = now() + EAGER_HAVES_AFTER_OPEN + Duration::SECOND;
    haves_and_paces(&mut f, p, t, false);
    f.sched.consume(Bin(0), t, &f.swarm, &mut q);
    assert_eq!(haves_and_paces(&mut f, p, t, false).0, 1);
    f.sched.consume(Bin(2), t, &f.swarm, &mut q);
    f.sched.run(t, &mut f.swarm, &mut q);
    assert!(f.sched.channels[&p].haves_due);
}

#[test]
fn a_seed_asks_lazy_haves_of_every_neighbour_it_doesnt_push_to() {
    let mut f = fixture(seed_hybrid(1));
    let mut q = MockQueue::default();
    let a = add_ready(&mut f, &mut q, 0);
    let b = add_ready(&mut f, &mut q, 1);
    f.sched.run(now(), &mut f.swarm, &mut q);
    for p in [a, b] {
        assert_eq!(f.sched.channels[&p].pace_out, codec::HavePace::Lazy);
        // The handshake carries it.
        let (_, paces) = haves_and_paces(&mut f, p, now(), false);
        assert_eq!(paces, vec![codec::HavePace::Lazy]);
    }
    let st = f.sched.push_stats();
    assert_eq!(
        (st.pace_channels, st.have_lazy_out, st.have_lazy_in),
        (2, 2, 0)
    );
}

/// A hybrid viewer of `streams` streams whose stream 0 has an open parent:
/// every munro is announced first by the parent, then `contender_lag`
/// later by the contender and each bystander its lag later; with `pushes`,
/// the parent pushes each munro but that one 10 ms after announcing it.
struct PaceRig {
    f: Fixture,
    q: MockQueue,
    parent: PeerKey,
    contender: PeerKey,
    /// Each with its lag.
    bystanders: Vec<(PeerKey, Duration)>,
    contender_lag: Duration,
    /// No more munros come.
    quiet: bool,
    /// The parent pushes every munro but this one.
    pushes: Option<u64>,
    /// The last tick.
    now: Time,
    /// The next munro, and when the parent announces it.
    munro: u64,
    next: Time,
    /// The announcements and pushes due later: time, peer, munro, push.
    pending: Vec<(Time, PeerKey, u64, bool)>,
}

/// Munros come every this long.
const MUNRO_EVERY: Duration = Duration::from_millis(100);

impl PaceRig {
    fn new(streams: usize, contender_lag: Duration, bystander_ms: &[i64]) -> PaceRig {
        let key = strims_crypto::key_from_seed(&[5; 32]);
        let swarm = Swarm::new(SwarmId::new(&key.public), hybrid(streams)).unwrap();
        let mut f = fixture_peers(swarm, 2 + bystander_ms.len());
        let mut q = MockQueue::default();
        let parent = add_ready(&mut f, &mut q, 0);
        let contender = add_ready(&mut f, &mut q, 1);
        let bystanders: Vec<(PeerKey, Duration)> = bystander_ms
            .iter()
            .enumerate()
            .map(|(i, &ms)| (add_ready(&mut f, &mut q, 2 + i), Duration::from_millis(ms)))
            .collect();
        f.sched.s.first_chunk_set = true;
        assert!(f.sched.do_stream_sub(parent, 0, Bin(0)));
        assert_eq!(
            f.sched.handle_stream_open(parent, 0, Bin(0), now(), &mut q),
            Ok(StreamOpenOutcome::Accepted)
        );
        // The first writes' handshakes and pings go.
        let peers: Vec<PeerKey> = f.sched.channels.keys().copied().collect();
        for p in peers {
            haves_and_paces(&mut f, p, now(), true);
        }
        PaceRig {
            f,
            q,
            parent,
            contender,
            bystanders,
            contender_lag,
            quiet: false,
            pushes: None,
            now: now(),
            munro: 0,
            next: now(),
            pending: Vec::new(),
        }
    }

    /// Announces what is due by `t`, then runs the tick at `t`.
    fn run(&mut self, t: Time) {
        while !self.quiet && self.next <= t {
            let k = self.munro;
            self.pending.push((self.next, self.parent, k, false));
            if self.pushes.is_some_and(|skip| skip != k) {
                let at = self.next + Duration::from_millis(10);
                self.pending.push((at, self.parent, k, true));
            }
            self.pending
                .push((self.next + self.contender_lag, self.contender, k, false));
            for &(b, lag) in &self.bystanders {
                self.pending.push((self.next + lag, b, k, false));
            }
            self.munro += 1;
            self.next += MUNRO_EVERY;
        }
        self.pending.sort();
        let due = self.pending.iter().take_while(|e| e.0 <= t).count();
        for (at, peer, k, push) in self.pending.drain(..due) {
            let (f, q) = (&mut self.f, &mut self.q);
            let b = Bin::new(6, k);
            if push {
                f.sched.consume(b, at, &f.swarm, q);
                f.sched
                    .handle_data(peer, b, Time::NIL, None, true, true, at, Bin(0), q);
            } else {
                assert!(f.sched.handle_have(peer, b, at));
            }
        }
        if self.pushes.is_some() {
            self.f.sched.expire_push(t, &mut self.q);
        }
        self.f.sched.run(t, &mut self.f.swarm, &mut self.q);
        self.now = t;
    }

    /// Runs ticks to `t`, every 100 ms.
    fn run_to(&mut self, t: Time) {
        while self.now < t {
            let at = (self.now + Duration::from_millis(100)).min(t);
            self.run(at);
        }
    }

    fn pace(&self, p: PeerKey) -> codec::HavePace {
        self.f.sched.channels[&p].pace_out
    }

    /// The parent's, the contender's and the bystanders' paces.
    fn paces(&self) -> Vec<codec::HavePace> {
        [self.parent, self.contender]
            .into_iter()
            .chain(self.bystanders.iter().map(|b| b.0))
            .map(|p| self.pace(p))
            .collect()
    }
}

use codec::HavePace::{Lazy, Prompt};

#[test]
fn a_viewer_asks_lazy_haves_of_a_bystander_behind_its_parent() {
    let mut r = PaceRig::new(1, Duration::from_millis(60), &[400]);
    // Before the first parent check, everyone is prompt.
    assert_eq!(r.paces(), [Prompt; 3]);
    // Short of the next ping.
    let t = now() + Duration::from_millis(900);
    r.run_to(t);
    // The parent and a contender within PACE_MARGIN of it stay prompt.
    assert_eq!(r.paces(), [Prompt, Prompt, Lazy]);
    let by = r.bystanders[0].0;
    assert!(r.q.enqueued.contains(&(by, r.f.sched.s.key)));
    let st = r.f.sched.push_stats();
    assert_eq!((st.pace_channels, st.have_lazy_out), (3, 1));
    // The pace rides a frame that carries something else, once.
    assert_eq!(haves_and_paces(&mut r.f, by, t, false).1, vec![]);
    assert_eq!(haves_and_paces(&mut r.f, by, t, true).1, vec![Lazy]);
    assert_eq!(haves_and_paces(&mut r.f, by, t, true).1, vec![]);

    // A neighbour past the margin is lazy too.
    let mut r = PaceRig::new(1, push::PACE_MARGIN + Duration::from_millis(50), &[400]);
    r.run_to(now() + Duration::SECOND);
    assert_eq!(r.paces(), [Prompt, Lazy, Lazy]);
}

#[test]
fn a_viewer_asks_prompt_haves_of_everyone_while_a_stream_lacks_a_parent() {
    // Stream 1 has none: it grafts by every neighbour's lag.
    let mut r = PaceRig::new(2, Duration::from_millis(60), &[400, 450, 500]);
    for k in 1..=4 {
        r.run_to(now() + Duration::from_millis(500) * k);
        assert_eq!(r.paces(), [Prompt; 5], "{k}");
    }
}

#[test]
fn a_miss_with_no_candidate_but_the_parent_asks_prompt_haves_of_everyone() {
    // The parent pushes each munro before anyone else announces it, so
    // nobody else is ahead of us: no neighbour is a candidate, and none
    // but the parent is prompt.
    let mut r = PaceRig::new(1, Duration::from_millis(60), &[400, 450, 500]);
    r.pushes = Some(10);
    r.run_to(now() + Duration::from_millis(900));
    assert_eq!(r.paces(), [Prompt, Lazy, Lazy, Lazy, Lazy]);
    // Munro 10, announced at 1 s, misses at the check after: the contender
    // announced it before we held it, so it alone is the stream's
    // candidate ...
    let missed = now() + Duration::SECOND + push::PARENT_CHECK_INTERVAL / 5;
    r.run_to(missed);
    let st = r.f.sched.push_stats();
    assert!(st.misses > 0);
    assert_eq!(st.pruned, 0);
    assert_eq!(r.paces(), [Prompt, Prompt, Lazy, Lazy, Lazy]);
    // ... until we hold newer munros than anyone announced before us: then
    // there is none, and everyone is prompt for the rest of the span.
    r.run_to(missed + push::PARENT_CHECK_INTERVAL);
    assert_eq!(r.paces(), [Prompt; 5]);
    r.run_to(missed + push::PACE_MISS_SPAN);
    assert_eq!(r.paces(), [Prompt, Lazy, Lazy, Lazy, Lazy]);
}

#[test]
fn a_miss_asks_prompt_haves_of_its_streams_best_candidates_for_a_span() {
    let mut r = PaceRig::new(1, Duration::from_millis(60), &[400, 450, 500]);
    // Short of the parent's silence prune.
    let t = now() + Duration::from_millis(900);
    r.run_to(t);
    assert_eq!(r.paces(), [Prompt, Prompt, Lazy, Lazy, Lazy]);
    // The parent pushes nothing: its deadlines pass.
    r.f.sched.expire_push(t, &mut r.q);
    assert!(r.f.sched.push_stats().misses > 0);
    assert_eq!(r.f.sched.push_stats().pruned, 0);
    // The PACE_FALLBACK_K best but the parent: the contender and the first
    // two bystanders.
    r.run_to(t + push::PARENT_CHECK_INTERVAL);
    assert_eq!(r.paces(), [Prompt, Prompt, Prompt, Prompt, Lazy]);
    r.run_to(t + push::PACE_MISS_SPAN + push::PARENT_CHECK_INTERVAL);
    assert_eq!(r.paces(), [Prompt, Prompt, Lazy, Lazy, Lazy]);
}

#[test]
fn a_lost_parent_makes_every_neighbour_prompt_at_once_and_for_a_span() {
    let mut r = PaceRig::new(1, Duration::from_millis(60), &[400, 450, 500, 550]);
    let t = now() + Duration::from_millis(900);
    r.run_to(t);
    assert_eq!(r.paces(), [Prompt, Prompt, Lazy, Lazy, Lazy, Lazy]);
    // The parent sheds us.
    let parent = r.parent;
    assert_eq!(
        r.f.sched
            .handle_stream_close(parent, 0, Bin(0), t, &mut r.q),
        Ok(())
    );
    assert_eq!(r.paces(), [Prompt; 6]);
    // The contender is grafted at the next check; the span holds the rest
    // prompt past it.
    r.run_to(t + push::PARENT_CHECK_INTERVAL);
    let opened = r.contender;
    let at = t + push::PARENT_CHECK_INTERVAL;
    assert_eq!(
        r.f.sched
            .handle_stream_open(opened, 0, Bin(0), at, &mut r.q),
        Ok(StreamOpenOutcome::Accepted)
    );
    r.run_to(at + push::PARENT_CHECK_INTERVAL);
    assert_eq!(r.paces(), [Prompt; 6]);
    r.run_to(at + push::PACE_REVIEW_SPAN + push::PARENT_CHECK_INTERVAL * 2);
    assert!(r.bystanders.iter().all(|b| r.pace(b.0) == Lazy));
}

#[test]
fn a_pace_review_asks_prompt_haves_of_everyone_for_its_span() {
    let mut r = PaceRig::new(1, Duration::from_millis(60), &[400, 450, 500, 550]);
    // The first check comes at once and sets the review clock.
    r.run_to(now() + Duration::from_millis(100));
    let first = now() + Duration::from_millis(100);
    let review = first + push::PACE_REVIEW;
    let mut prompt = Vec::new();
    let mut at = first;
    while at < review + push::PACE_REVIEW_SPAN * 2 {
        at += push::PARENT_CHECK_INTERVAL;
        r.run_to(at);
        let all = r.paces().iter().all(|&p| p == Prompt);
        let any = r.bystanders.iter().any(|b| r.pace(b.0) == Prompt);
        assert_eq!(all, any, "{at:?}");
        prompt.push((at, all));
    }
    let prompt: Vec<Time> = prompt.iter().filter(|x| x.1).map(|x| x.0).collect();
    let (lo, hi) = (*prompt.first().unwrap(), *prompt.last().unwrap());
    assert!(
        lo >= review && lo < review + push::PARENT_CHECK_INTERVAL,
        "{prompt:?}"
    );
    assert!(
        hi < review + push::PACE_REVIEW_SPAN + push::PARENT_CHECK_INTERVAL,
        "{prompt:?}"
    );
    assert!(r.bystanders.iter().all(|b| r.pace(b.0) == Lazy));
}

#[test]
fn a_seed_asks_prompt_haves_of_its_holders_and_lazy_of_the_rest() {
    let mut f = fixture(seed_hybrid(1));
    let mut q = MockQueue::default();
    let holder = add_ready(&mut f, &mut q, 0);
    let rest = [add_ready(&mut f, &mut q, 1), add_ready(&mut f, &mut q, 2)];
    f.sched.run(now(), &mut f.swarm, &mut q);
    assert_eq!(f.sched.channels[&holder].pace_out, Lazy);
    // Its frames back carry the acknowledgements of our pushes: prompt at
    // once, and at every tick while it holds a copy.
    let t = now() + Duration::from_millis(100);
    assert_eq!(
        f.sched
            .handle_stream_request(holder, 0, Bin(0), Bin(0), t, &mut q),
        Ok(true)
    );
    assert_eq!(f.sched.push_stats().children, 1);
    assert_eq!(f.sched.channels[&holder].pace_out, Prompt);
    f.sched
        .run(t + Duration::from_millis(100), &mut f.swarm, &mut q);
    assert_eq!(f.sched.channels[&holder].pace_out, Prompt);
    for p in rest {
        assert_eq!(f.sched.channels[&p].pace_out, Lazy);
    }
    // Unsubscribed, it is one of the rest.
    assert_eq!(f.sched.handle_stream_cancel(holder, 0, now()), Ok(()));
    f.sched
        .run(t + Duration::from_millis(200), &mut f.swarm, &mut q);
    assert_eq!(f.sched.channels[&holder].pace_out, Lazy);
}

#[test]
fn a_viewer_asks_prompt_haves_of_its_child() {
    let mut r = PaceRig::new(1, Duration::from_millis(60), &[400, 450]);
    let t = now() + Duration::from_millis(900);
    r.run_to(t);
    assert_eq!(r.paces(), [Prompt, Prompt, Lazy, Lazy]);
    // A bystander far behind the parent subscribes to us.
    let child = r.bystanders[0].0;
    assert_eq!(
        r.f.sched
            .handle_stream_request(child, 0, Bin(0), Bin(0), t, &mut r.q),
        Ok(true)
    );
    assert_eq!(r.f.sched.push_stats().children, 1);
    assert_eq!(r.pace(child), Prompt);
    r.run_to(t + Duration::SECOND);
    assert_eq!(r.paces(), [Prompt, Prompt, Prompt, Lazy]);
}

// --- the seed log -------------------------------------------------------------

/// Turns the scheduler's request log on, and so a seed's seed log.
fn seed_log_on(f: &mut Fixture) {
    f.sched.set_request_log(true);
}

#[test]
fn the_seed_log_is_on_only_at_a_seed() {
    for (options, on) in [(hybrid(1), false), (seed_hybrid(1), true)] {
        let mut f = fixture(options);
        seed_log_on(&mut f);
        assert_eq!(f.sched.s.seed_log.is_some(), on);
        f.sched.set_request_log(false);
        assert!(f.sched.s.seed_log.is_none());
    }
}

/// A seed that declines a stream no one takes from it logs the request
/// with no subscriber before it (the invariant that it never does breaks
/// here), and the rule that declined it.
#[test]
fn the_seed_log_records_a_decline_of_an_uncovered_stream() {
    use seed_log::{SeedDecisionKind, SeedRequest};
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    seed_log_on(&mut f);
    let t = now();
    assert!(ask(&mut f, &mut q, peers[0], 0, t));
    // One copy, and it has its holder: the next neighbour is declined
    // stream 1, which no one takes from the seed.
    assert!(!ask(&mut f, &mut q, peers[1], 1, t));
    let log = f.sched.take_seed_log(false, now());
    let requests: Vec<(Option<PeerKey>, SeedRequest)> = log
        .decisions
        .iter()
        .filter_map(|d| match d.kind {
            SeedDecisionKind::Request(r) => Some((d.peer, r)),
            _ => None,
        })
        .collect();
    let row = |r: SeedRequest| {
        (
            r.stream,
            r.granted,
            r.rule,
            r.subscribers,
            r.holders,
            r.copies,
        )
    };
    assert_eq!(requests.len(), 2, "{log:?}");
    assert_eq!(requests[0].0, Some(peers[0]));
    assert_eq!(
        row(requests[0].1),
        (0, true, crate::AdmitRule::SeedHolder, 0, Some(0), Some(1))
    );
    assert_eq!(requests[1].0, Some(peers[1]));
    assert_eq!(
        row(requests[1].1),
        (1, false, crate::AdmitRule::SeedNoCopy, 0, Some(1), Some(1))
    );
    // The first became a holder as its request was granted, before its
    // answer.
    assert!(
        matches!(
            log.decisions[0].kind,
            SeedDecisionKind::HolderJoined {
                satellite: false,
                holders: 1,
                copies: 1,
                ..
            }
        ),
        "{log:?}"
    );
    assert_eq!(log.decisions[0].peer, Some(peers[0]));
    assert_eq!(log.lost, 0);
    assert_eq!(f.sched.take_seed_log(false, now()), Default::default());
}

/// A seed of one stream with the seed log on, its neighbour subscribed,
/// and a writer of 1 KiB chunks, 8 a signature.
fn logged_seed() -> (Fixture, MockQueue, PeerKey, crate::Writer) {
    let (writer, swarm) = crate::Writer::new(
        crate::WriterOptions {
            swarm_options: SwarmOptions {
                chunk_size: 1024,
                chunks_per_signature: 8,
                ..seed_hybrid(1)
            },
            key: strims_crypto::key_from_seed(&[5; 32]),
        },
        now(),
    )
    .unwrap();
    let mut f = fixture_with(swarm);
    seed_log_on(&mut f);
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    assert!(ask(&mut f, &mut q, p, 0, now()));
    (f, q, p, writer)
}

/// Writes `b` to `p` from `t` at `at` (a push at High, an answer at the
/// hybrid's Scavenger), in a frame of `room` bytes that holds nothing
/// else.
#[allow(clippy::too_many_arguments)]
fn write_at(
    f: &mut Fixture,
    q: &mut MockQueue,
    p: PeerKey,
    b: Bin,
    t: Time,
    pri: PeerPriority,
    at: Time,
    room: usize,
) -> Result<Bin, WriteDataError> {
    let mut buf = vec![0u8; room];
    let mut cw = MeteredWriter::new(&mut buf, 1);
    f.sched
        .write_data(p, b, t, pri, at, &f.swarm, &mut cw, true, q)
}

/// Every fate a send of the seed's meets, each logged once as its send
/// ends: written, stale, cancelled (by a CANCEL before the push was queued
/// and by one while it was), unwritable, refused by a full queue, and
/// still queued when the channel closed; an answer written. A CANCEL is
/// logged with where the push stood: not yet queued, queued, or written.
#[test]
fn the_seed_log_ends_each_send_by_its_fate() {
    use seed_log::{CancelOpen, SeedClose, SeedDecisionKind, SendFate, SendHow};
    let (mut f, mut q, p, mut writer) = logged_seed();
    let ms = Duration::from_millis;
    let t = now();
    // A CANCEL of chunk 7 before it was published.
    f.sched.handle_cancel(p, Bin(14), Bin(0), t, &mut q);
    writer.write(&mut f.swarm, t, &[7; 8 * 1024]).unwrap();
    drain_published(&mut f, &mut q, t);
    assert_eq!(q.pushed.len(), 8);
    let w = |f: &mut Fixture, q: &mut MockQueue, b: u64, pri, at, room| {
        write_at(f, q, p, Bin(b), t, pri, at, room)
    };
    let high = PeerPriority::High;
    assert_eq!(w(&mut f, &mut q, 0, high, t + ms(5), 4096), Ok(Bin(0)));
    let stale = t + push::PUSH_STALE + ms(1);
    assert!(w(&mut f, &mut q, 2, high, stale, 4096).is_err());
    let cancel = t + ms(10);
    f.sched.handle_cancel(p, Bin(4), Bin(0), cancel, &mut q);
    assert!(w(&mut f, &mut q, 4, high, t + ms(20), 4096).is_err());
    f.sched.handle_cancel(p, Bin(0), Bin(0), t + ms(30), &mut q);
    // Too large for an empty frame: dropped.
    assert!(w(&mut f, &mut q, 6, high, t + ms(40), 64).is_err());
    assert!(w(&mut f, &mut q, 14, high, t + ms(40), 4096).is_err());
    let answer = f.sched.s.answer_priority();
    assert_eq!(w(&mut f, &mut q, 8, answer, t + ms(50), 4096), Ok(Bin(8)));
    // The peer's queue is full for the next signature's pushes.
    q.full = true;
    let later = t + ms(100);
    writer.write(&mut f.swarm, later, &[8; 8 * 1024]).unwrap();
    drain_published(&mut f, &mut q, later);
    let end = t + ms(200);
    f.sched.close_channel(p, &f.swarm, end, &mut q);

    let log = f.sched.take_seed_log(false, now());
    assert_eq!(log.lost, 0);
    let sends: Vec<(u64, SendHow, SendFate, Option<Time>)> = log
        .sends
        .iter()
        .map(|s| {
            assert_eq!((s.peer, s.stream), (p, 0));
            (s.bin.0, s.how, s.fate, s.cancel)
        })
        .collect();
    let push = SendHow::Push;
    let mut want = vec![
        (0, push, SendFate::Written, None),
        (2, push, SendFate::Stale, None),
        (4, push, SendFate::Cancelled, Some(cancel)),
        (6, push, SendFate::Dropped, None),
        (14, push, SendFate::Cancelled, Some(t)),
        (8, SendHow::Answer, SendFate::Written, None),
    ];
    want.extend(
        (16..32)
            .step_by(2)
            .map(|b| (b, push, SendFate::Refused, None)),
    );
    want.extend([8, 10, 12].map(|b| (b, push, SendFate::Closed, None)));
    assert_eq!(sends, want);
    // The writes' times and sizes; a written push went to a subscriber.
    let s = &log.sends;
    assert_eq!((s[0].queued, s[0].ended), (t, t + ms(5)));
    assert!(s[0].bytes > 1024 && s[0].subscribed, "{:?}", s[0]);
    assert!(s[5].bytes > 1024, "{:?}", s[5]);
    assert!(s[1..5].iter().all(|x| x.bytes == 0));
    assert_eq!(s[6].queued, later);
    assert!(s[14..].iter().all(|x| x.ended == end && x.queued == t));
    // The push counters count the drops alike.
    let st = f.sched.push_stats();
    assert_eq!((st.stale_drops, st.suppressed), (1, 2));

    let cancels: Vec<(u64, CancelOpen)> = log
        .decisions
        .iter()
        .filter_map(|d| match d.kind {
            SeedDecisionKind::Cancel { bin, open, .. } => Some((bin.0, open)),
            _ => None,
        })
        .collect();
    assert_eq!(
        cancels,
        [
            (14, CancelOpen::None),
            (4, CancelOpen::Queued),
            (0, CancelOpen::Written)
        ]
    );
    // The subscription ended with the channel.
    assert!(log.decisions.iter().any(|d| matches!(
        d.kind,
        SeedDecisionKind::Closed {
            stream: 0,
            why: SeedClose::Channel,
            subscribers: 0
        }
    )));
}

/// A scheduler that goes ends the pushes still queued as closed, and
/// hands its records over.
#[test]
fn a_seed_log_closes_its_open_pushes_when_its_scheduler_goes() {
    use seed_log::SendFate;
    let (mut f, mut q, _, mut writer) = logged_seed();
    let t = now();
    writer.write(&mut f.swarm, t, &[7; 8 * 1024]).unwrap();
    drain_published(&mut f, &mut q, t);
    let end = t + Duration::SECOND;
    let log = f.sched.take_seed_log(true, end);
    assert_eq!(log.sends.len(), 8);
    assert!(
        log.sends
            .iter()
            .all(|s| s.fate == SendFate::Closed && s.ended == end && s.queued == t)
    );
}

/// The tap's holder events: a holder joins with its grant, as a holder of
/// a copy, and a silent one barred leaves, each subscription it had shed
/// after the leave.
#[test]
fn the_tap_gives_a_holder_its_join_and_its_leaves_sheds() {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    f.sched.s.tap.set(true);
    let ms = Duration::from_millis;
    let mut t = now();
    assert!(ask(&mut f, &mut q, peers[0], 0, t));
    let mut events = tapped(&mut f);
    for _ in 0..6 {
        let next = t + push::seed::ALLOC_CHECK_INTERVAL;
        publish(&mut f, t, next);
        if subscribed(&f, peers[0], 0) {
            push_to(&mut f, peers[0], t, t + ms(5), None);
        }
        f.sched.set_upload(push::UploadInfo {
            rate: 2_000_000,
            busy: 1.0,
            ..Default::default()
        });
        f.sched.run_push(next, &mut q);
        events.extend(tapped(&mut f));
        t = next;
    }
    let of_peer: Vec<TapKind> = events
        .iter()
        .filter(|e| e.peer == Some(peers[0]))
        .map(|e| e.kind)
        .collect();
    assert!(
        matches!(of_peer[0], TapKind::HolderJoined { satellite: false }),
        "{of_peer:?}"
    );
    let at = of_peer
        .iter()
        .position(|k| matches!(k, TapKind::HolderLeft { .. }))
        .unwrap();
    assert!(
        matches!(
            of_peer[at],
            TapKind::HolderLeft {
                why: crate::HolderLeft::Silent,
                ..
            }
        ),
        "{of_peer:?}"
    );
    assert_eq!(
        of_peer[at + 1],
        TapKind::Shed {
            stream: 0,
            why: crate::Shed::HolderLeft
        }
    );
    assert!(!subscribed(&f, peers[0], 0));
}

/// The seed log's leaves, bars and checks: a holder that declares none of
/// its pushes is checked once a check, its due push undeclared, barred at
/// the third, and leaves, its subscription closing.
#[test]
fn the_seed_log_records_a_silent_holders_checks_and_bar() {
    use seed_log::{SeedBar, SeedClose, SeedDecisionKind};
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    seed_log_on(&mut f);
    let ms = Duration::from_millis;
    let mut t = now();
    assert!(ask(&mut f, &mut q, peers[0], 0, t));
    // Its push each interval is written, never declared.
    for _ in 0..6 {
        let next = t + push::seed::ALLOC_CHECK_INTERVAL;
        publish(&mut f, t, next);
        if subscribed(&f, peers[0], 0) {
            push_to(&mut f, peers[0], t, t + ms(5), None);
        }
        f.sched.set_upload(push::UploadInfo {
            rate: 2_000_000,
            busy: 1.0,
            ..Default::default()
        });
        f.sched.run_push(next, &mut q);
        t = next;
    }
    let log = f.sched.take_seed_log(false, now());
    let checks: Vec<(bool, u8)> = log
        .decisions
        .iter()
        .filter_map(|d| match d.kind {
            SeedDecisionKind::Check(c) if d.peer == Some(peers[0]) => Some((c.judged, c.silent)),
            _ => None,
        })
        .collect();
    // No push is due at the first check, nor judged at the second (written
    // less than ANNOUNCE_TIMEOUT before); then one a check, undeclared.
    assert_eq!(
        checks[..4],
        [(false, 0), (true, 1), (true, 2), (true, 3)],
        "{checks:?}"
    );
    let kinds: Vec<&str> = log
        .decisions
        .iter()
        .filter(|d| d.peer == Some(peers[0]))
        .map(|d| d.kind.name())
        .collect();
    let at = kinds.iter().position(|&k| k == "barred").unwrap();
    assert_eq!(
        kinds[at - 1..at + 3],
        ["check", "barred", "holder_left", "closed"]
    );
    let barred = log
        .decisions
        .iter()
        .find_map(|d| match d.kind {
            SeedDecisionKind::Barred {
                why, until, bars, ..
            } => Some((why, until - d.at, bars)),
            _ => None,
        })
        .unwrap();
    assert_eq!(barred, (SeedBar::Silent, push::seed::HOLDER_BAR, 1));
    assert!(log.decisions.iter().any(|d| matches!(
        d.kind,
        SeedDecisionKind::Closed {
            why: SeedClose::Left(crate::HolderLeft::Silent),
            ..
        }
    )));
    // The allocation's window, a row a check.
    let windows = log
        .decisions
        .iter()
        .filter(|d| matches!(d.kind, SeedDecisionKind::Window(_)))
        .count();
    assert_eq!(windows, 6);
}

/// In the HAVE world a push of a chunk the peer's HAVEs announced is
/// suppressed at write time, and logged so.
#[test]
fn the_seed_log_ends_a_push_the_peer_announced_as_suppressed() {
    use seed_log::SendFate;
    let (mut f, mut q, p, mut writer) = logged_seed();
    let t = now();
    writer.write(&mut f.swarm, t, &[7; 8 * 1024]).unwrap();
    drain_published(&mut f, &mut q, t);
    assert!(f.sched.handle_have(p, Bin(2), t));
    let r = write_at(&mut f, &mut q, p, Bin(2), t, PeerPriority::High, t, 4096);
    assert!(r.is_err());
    let log = f.sched.take_seed_log(false, t);
    let s = log.sends.iter().find(|s| s.bin == Bin(2)).unwrap();
    assert_eq!((s.fate, s.declared), (SendFate::Suppressed, true));
    assert_eq!(f.sched.push_stats().suppressed, 1);
}

/// The first wave's ramp in the seed log: the requests its copies don't
/// cover are deferred, each answered later (a request row), and the
/// window rows follow the first wave and each step that grew it.
#[test]
fn the_seed_log_records_the_ramps_deferred_requests_and_windows() {
    use seed_log::{SeedDecisionKind, WindowPhase};
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    seed_log_on(&mut f);
    let step = push::seed::RAMP_STEP;
    publish(&mut f, now() - Duration::SECOND, now());
    ramp_upload(&mut f, 0.0, 0);
    for &p in &peers {
        ask(&mut f, &mut q, p, 0, now());
    }
    let t = now() + step;
    f.sched.run_push(t, &mut q);
    let log = f.sched.take_seed_log(false, now());
    let deferred: Vec<Option<PeerKey>> = log
        .decisions
        .iter()
        .filter(|d| matches!(d.kind, SeedDecisionKind::Deferred { stream: 0 }))
        .map(|d| d.peer)
        .collect();
    assert_eq!(
        deferred,
        peers[2..].iter().map(|&p| Some(p)).collect::<Vec<_>>()
    );
    // The step to four copies answers the next two: granted, after their
    // deferral.
    let granted: Vec<(Option<PeerKey>, Time)> = log
        .decisions
        .iter()
        .filter_map(|d| match d.kind {
            SeedDecisionKind::Request(r) if r.granted => Some((d.peer, d.at)),
            _ => None,
        })
        .collect();
    assert_eq!(
        granted,
        [
            (Some(peers[0]), now()),
            (Some(peers[1]), now()),
            (Some(peers[2]), t),
            (Some(peers[3]), t)
        ]
    );
    let windows: Vec<(WindowPhase, usize)> = log
        .decisions
        .iter()
        .filter_map(|d| match d.kind {
            SeedDecisionKind::Window(w) => Some((w.phase, w.copies)),
            _ => None,
        })
        .collect();
    // The step's run_push checks the allocation too: a window row a check.
    assert_eq!(
        windows,
        [
            (WindowPhase::FirstWave, 2),
            (WindowPhase::Ramp, 4),
            (WindowPhase::Check, 4)
        ]
    );
}

/// A holder's STREAM_CANCEL of a stream of its copy is a release the seed
/// keeps for a near satellite; the same cancel of a non-holder's
/// subscription isn't kept.
#[test]
fn the_seed_log_records_a_holders_release() {
    use seed_log::SeedDecisionKind;
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    seed_log_on(&mut f);
    let ms = Duration::from_millis;
    for s in 0..4 {
        assert!(ask(&mut f, &mut q, peers[1], s, now()));
    }
    let t = alloc_check(&mut f, &mut q, now(), &[peers[1]], ms(5), (600_000, 1.0));
    f.sched.take_seed_log(false, now());
    f.sched.handle_stream_cancel(peers[1], 3, t).unwrap();
    // A STREAM_CANCEL of no subscription is no release.
    f.sched.handle_stream_cancel(peers[2], 0, t).unwrap();
    let log = f.sched.take_seed_log(false, now());
    let released: Vec<(Option<PeerKey>, SeedDecisionKind)> =
        log.decisions.iter().map(|d| (d.peer, d.kind)).collect();
    assert_eq!(
        released,
        [(
            Some(peers[1]),
            SeedDecisionKind::Released {
                stream: 3,
                subscribers: 0,
                kept: true
            }
        )]
    );
}

/// The answer gate's pace is logged as it changes, not at every tick, and
/// a reading's move under a ms is no change.
#[test]
fn the_seed_log_records_the_answer_rate_as_it_changes() {
    use seed_log::SeedDecisionKind;
    let mut f = fixture(seed_hybrid(1));
    seed_log_on(&mut f);
    let ms = Duration::from_millis;
    let t = now();
    f.sched.seed_answer_rate(1000, None, false, t);
    f.sched.seed_answer_rate(1000, None, false, t + ms(10));
    f.sched
        .seed_answer_rate(1000, Some(ms(60)), true, t + ms(20));
    // A reading that moves by less than the ms the tables write is none.
    f.sched.seed_answer_rate(
        1000,
        Some(ms(60) + Duration::from_micros(400)),
        true,
        t + ms(30),
    );
    f.sched
        .seed_answer_rate(1000, Some(ms(61)), true, t + ms(40));
    let log = f.sched.take_seed_log(false, now());
    let rates: Vec<(Time, SeedDecisionKind)> =
        log.decisions.iter().map(|d| (d.at, d.kind)).collect();
    assert_eq!(
        rates,
        [
            (
                t,
                SeedDecisionKind::AnswerRate {
                    rate: 1000,
                    reading: None,
                    engaged: false
                }
            ),
            (
                t + ms(20),
                SeedDecisionKind::AnswerRate {
                    rate: 1000,
                    reading: Some(ms(60)),
                    engaged: true
                }
            ),
            (
                t + ms(40),
                SeedDecisionKind::AnswerRate {
                    rate: 1000,
                    reading: Some(ms(61)),
                    engaged: true
                }
            )
        ]
    );
}

#[test]
fn push_stats_carry_the_floor_the_seeds_budget_grew_from() {
    let floor = |latest_floor| {
        let mut f = adaptive_seed(4, 2);
        let mut q = MockQueue::default();
        let p = ready_channel(&mut f, &mut q);
        for s in 0..4 {
            f.sched
                .handle_stream_request(p, s, Bin(0), Bin(0), now(), &mut q)
                .unwrap();
        }
        let t = now() + Duration::from_secs(1);
        publish(&mut f, now(), t);
        f.sched.set_upload(push::UploadInfo {
            rate: 900_000,
            busy: 1.0,
            reading: CapacityReading::Busy(BusyReading {
                latest_floor,
                written_peak: 1_800_000.0,
                ..Default::default()
            }),
            ..Default::default()
        });
        f.sched.run_push(t, &mut q);
        // Not measured yet: no floor read.
        let before = f.sched.push_stats().seed_latest_floor_ms;
        publish(&mut f, t, t + push::seed::ALLOC_MEASURE);
        let t = t + push::seed::ALLOC_MEASURE;
        f.sched.run_push(t, &mut q);
        (before, f.sched.push_stats().seed_latest_floor_ms)
    };
    // The check reads the floor it was handed, none where it had none.
    assert_eq!(floor(Some(Duration::from_millis(12))), (None, Some(12)));
    assert_eq!(floor(None), (None, None));
}

/// An adaptive seed at 4 streams past its measuring, with `info` the upload
/// its checks read, and the time of its first measured check.
fn measured_seed(info: push::UploadInfo) -> (Fixture, MockQueue, Time) {
    let mut f = adaptive_seed(4, 2);
    let mut q = MockQueue::default();
    let p = ready_channel(&mut f, &mut q);
    for s in 0..4 {
        f.sched
            .handle_stream_request(p, s, Bin(0), Bin(0), now(), &mut q)
            .unwrap();
    }
    f.sched.set_upload(info);
    let mut t = now() + Duration::from_secs(1);
    publish(&mut f, now(), t);
    f.sched.run_push(t, &mut q);
    assert_eq!(f.sched.push_stats().seed_budget, 0);
    publish(&mut f, t, t + push::seed::ALLOC_MEASURE);
    t += push::seed::ALLOC_MEASURE;
    f.sched.run_push(t, &mut q);
    (f, q, t)
}

#[test]
fn a_seeds_measured_budget_takes_its_meters_reading() {
    // The busy time's of this is at most 1.5 times what was written.
    let main = push::UploadInfo {
        rate: 900_000,
        busy: 1.0,
        reading: CapacityReading::Busy(BusyReading {
            latest_floor: Some(Duration::from_millis(12)),
            written_peak: 900_000.0,
            ..Default::default()
        }),
        ..Default::default()
    };
    let stats = |info| {
        let (f, _, _) = measured_seed(info);
        let s = f.sched.push_stats();
        let read = (s.seed_budget_capacity, s.seed_latest_floor_ms);
        (read, s.seed_budget, s.seed_copies)
    };
    let of_main = stats(main);
    assert_eq!(of_main.0, (900_000, Some(12)));
    // The uplink meter's, with no bound of it ...
    let read = |capacity, hint| {
        stats(push::UploadInfo {
            reading: uplink(capacity),
            hint,
            ..main
        })
    };
    let up = read(Some(9_000_000.0), None);
    assert_eq!(up.0, (9_000_000, None));
    assert!(
        (9 * of_main.1..12 * of_main.1).contains(&up.1),
        "{up:?} {of_main:?}"
    );
    // ... but the capacity the driver knows, the least of the two ...
    let hint = Some(1_000_000);
    assert_eq!(read(Some(9_000_000.0), hint).0, (1_000_000, None));
    assert_eq!(read(Some(500_000.0), hint).0, (500_000, None));
    // ... which is the reading where there is none. Without both the budget
    // isn't measured.
    assert_eq!(read(None, hint).0, (1_000_000, None));
    assert_eq!(read(None, None), ((0, None), 0, 1));
    // The window's copies are the pushes' waits' word alone either way: one,
    // with none read.
    assert_eq!((of_main.2, up.2), (1, 1));
}

/// A budget the tap reports names the capacity reading it was measured from,
/// the push stats' too, beside the first wave's reading.
#[test]
fn the_tap_gives_a_budget_the_reading_it_was_measured_from() {
    let mut m = Metered::new(2_000.0);
    m.f.sched.s.tap.set(true);
    let before = m.f.sched.push_stats().seed_budget;
    let (after, _) = m.check(reads(1_000.0));
    assert!(after < before, "{before} {after}");
    let budgets: Vec<_> = tapped(&mut m.f)
        .into_iter()
        .filter_map(|e| match e.kind {
            TapKind::SeedBudget {
                budget,
                budget_capacity,
                ..
            } => Some((budget, budget_capacity)),
            _ => None,
        })
        .collect();
    let stats = m.f.sched.push_stats();
    assert!(stats.seed_budget_capacity > 0);
    assert_eq!(
        budgets,
        vec![(after as u64, Some(stats.seed_budget_capacity))]
    );
}

/// A budget once measured outlasts a meter without a reading: a check without
/// one leaves it, and cuts nothing.
#[test]
fn a_check_without_a_reading_leaves_the_budget() {
    let mut m = Metered::new(2_000.0);
    let stats = |m: &Metered| {
        let s = m.f.sched.push_stats();
        (s.seed_budget, s.seed_budget_capacity)
    };
    let before = stats(&m);
    assert!(before.0 > 4);
    for _ in 0..5 {
        let blind = push::UploadInfo {
            reading: uplink(None),
            ..reads(1.0).info()
        };
        m.f.sched.set_upload(blind);
        let next = m.t + push::seed::ALLOC_CHECK_INTERVAL;
        publish(&mut m.f, m.t, next);
        m.t = next;
        m.f.sched.run_push(next, &mut m.q);
        assert_eq!(stats(&m), before);
        assert!(!m.load().lowered);
    }
    assert_eq!(m.check(reads(1_000.0)), (6, true));
}

/// What a seed's first wave and its ramp open, by an uplink meter's reading of
/// so many copies and half of one, at 0.7 of the uplink, or none, that is of
/// units or not (`shown`), the busy time's being of `busy_times` and the uplink
/// busy so much of the time; and the copies that the wave says sized it.
fn wave_of(
    copies: Option<f64>,
    shown: bool,
    busy: f64,
    busy_times: f64,
) -> (usize, usize, Option<f64>) {
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    let step = push::seed::RAMP_STEP;
    publish(&mut f, now() - Duration::SECOND, now());
    let copy = f.sched.s.early_stream_rate(now()).unwrap() * 4.0;
    let capacity = |c: f64| (c + 0.5) * copy / 0.7;
    let info = push::UploadInfo {
        rate: (capacity(busy_times) * f64::max(busy, 0.05)) as u64,
        busy,
        latest_delay: Some(Duration::ZERO),
        reading: CapacityReading::Uplink(UplinkReading {
            capacity: copies.map(capacity),
            queue: false,
            shown,
        }),
        ..Default::default()
    };
    f.sched.set_upload(info);
    for &p in &peers {
        ask(&mut f, &mut q, p, 0, now());
    }
    let first = holders(&f).len();
    let mut t = now();
    for _ in 0..4 {
        publish(&mut f, t, t + step);
        t += step;
        for &p in &peers {
            ask(&mut f, &mut q, p, 0, t);
        }
        f.sched.run_push(t, &mut q);
    }
    let sized = f.sched.push_stats().seed_first_wave_capacity as f64;
    let sized = (sized > 0.0).then(|| (sized * 0.7 / copy - 0.5).round());
    (first, holders(&f).len(), sized)
}

/// A wave is sized at once by an uplink meter's reading that shows the uplink,
/// and ramps without one as by the busy time's before the uplink was busy,
/// however busy it is either way.
#[test]
fn a_first_wave_takes_an_uplink_meters_reading_that_shows_the_uplink() {
    for busy in [0.0, 0.4, 1.0] {
        // What the reading pays for at once, whatever the busy time reads, one
        // copy at least, and a window that takes over there.
        for (pays, copies) in [(0.2, 1), (1.0, 1), (3.0, 3), (5.0, 5), (9.0, 6)] {
            for busy_times in [0.2, 90.0] {
                let (first, _, sized) = wave_of(Some(pays), true, busy, busy_times);
                assert_eq!(first, copies, "{pays}");
                assert_eq!(sized, (copies > 1).then_some(pays), "{pays}");
            }
        }
        // Without one that does, two and a ramp, to what the busy time's pays
        // for, whatever the meter reads: a busy seed whose transports took what
        // its uplink can't carry reads four times what they took, and one that
        // just began what the copy it has cost.
        for pays in [Some(0.2), Some(1.0), Some(90.0), None] {
            for (busy_times, first, ramped) in [(0.2, 1, 2), (1.0, 1, 2), (3.0, 2, 3), (9.0, 2, 6)]
            {
                let wave = wave_of(pays, false, busy, busy_times);
                let want = (first, ramped, (first > 1).then_some(busy_times));
                assert_eq!(wave, want, "{pays:?} {busy}");
            }
        }
    }
}

/// A reading that comes to show the uplink as the first wave ramps bounds it
/// from there, and a wave it sized isn't opened again by one that no longer
/// does.
#[test]
fn a_ramp_takes_an_uplink_meters_reading_once_it_shows_the_uplink() {
    let step = push::seed::RAMP_STEP;
    let info = |capacity, shown| push::UploadInfo {
        rate: 100_000_000,
        latest_delay: Some(Duration::ZERO),
        reading: CapacityReading::Uplink(UplinkReading {
            capacity,
            queue: false,
            shown,
        }),
        ..Default::default()
    };
    // The copies after each step, the reading of so many and half a one shown
    // from step `from` on.
    let ramp = |pays: f64, from: usize| {
        let (mut f, mut q, peers) = adaptive_seed_with_rtts();
        publish(&mut f, now() - Duration::SECOND, now());
        let copy = f.sched.s.early_stream_rate(now()).unwrap() * 4.0;
        let capacity = Some((pays + 0.5) * copy / 0.7);
        let mut t = now();
        let mut out = Vec::new();
        for k in 0..6 {
            f.sched.set_upload(info(capacity, k >= from));
            for &p in &peers {
                ask(&mut f, &mut q, p, 0, t);
            }
            f.sched.run_push(t, &mut q);
            out.push(f.sched.push_stats().seed_copies);
            publish(&mut f, t, t + step);
            t += step;
        }
        out
    };
    assert_eq!(ramp(3.0, 9), [2, 4, 6, 6, 6, 6]);
    assert_eq!(ramp(3.0, 1), [2, 3, 3, 3, 3, 3]);
    assert_eq!(ramp(1.0, 1), [2, 2, 2, 2, 2, 2]);
    // Not below what it opened, and from the start at once.
    assert_eq!(ramp(3.0, 2), [2, 4, 4, 4, 4, 4]);
    assert_eq!(ramp(3.0, 0), [3, 3, 3, 3, 3, 3]);
    // Shown at the first request, and not at the next, where the busy time's
    // would pay for all.
    let (mut f, mut q, peers) = adaptive_seed_with_rtts();
    publish(&mut f, now() - Duration::SECOND, now());
    let copy = f.sched.s.early_stream_rate(now()).unwrap() * 4.0;
    f.sched.set_upload(info(Some(3.5 * copy / 0.7), true));
    ask(&mut f, &mut q, peers[0], 0, now());
    assert_eq!(f.sched.push_stats().seed_copies, 3);
    f.sched.set_upload(info(Some(90.5 * copy / 0.7), false));
    for &p in &peers {
        ask(&mut f, &mut q, p, 0, now());
    }
    assert_eq!(f.sched.push_stats().seed_copies, 3);
    assert_eq!(holders(&f).len(), 3);
}

/// Without uplink shares by allocation the window is what a reading pays for,
/// before the budget is measured too; where the uplink meter has none, or shows
/// nothing by it, it stays as it is.
#[test]
fn a_window_without_shares_stays_where_the_uplink_meter_reads_nothing() {
    use crate::SeedQos::{ByAllocation, Equal};
    for qos in [Equal, ByAllocation] {
        let mut f = adaptive_seed_with(4, 5, qos);
        let mut q = MockQueue::default();
        for i in 0..5 {
            add_ready(&mut f, &mut q, i);
        }
        let mut t = now();
        let mut check = |f: &mut Fixture, q: &mut MockQueue, reading| {
            f.sched.set_upload(push::UploadInfo {
                rate: 900_000,
                reading,
                ..Default::default()
            });
            let next = t + push::seed::ALLOC_CHECK_INTERVAL;
            publish(f, t, next);
            t = next;
            f.sched.run_push(t, q);
            f.sched.push_stats().seed_window
        };
        for _ in 0..6 {
            assert_eq!(check(&mut f, &mut q, uplink(None)), 1, "{qos:?}");
        }
        // Three copies' reading, as a slot is 102.4 kB/s; blind again it stays.
        let three = uplink(Some(13.5 * 102_400.0 / 0.7));
        let follows = if qos == Equal { 3 } else { 1 };
        for reading in [three, three, uplink(None), uplink(None)] {
            assert_eq!(check(&mut f, &mut q, reading), follows, "{qos:?}");
        }
    }
    // At the two checks before the first measure, at the rate since the first
    // chunk: so many copies' reading, shown or not.
    for (readings, windows) in [
        ([(4.0, false), (3.0, true)], [1, 3]),
        ([(3.0, true), (2.0, true)], [3, 3]),
        ([(2.0, true), (4.0, false)], [2, 2]),
        ([(2.0, true), (4.0, true)], [2, 4]),
    ] {
        let mut f = adaptive_seed_with(4, 5, Equal);
        let mut q = MockQueue::default();
        for i in 0..5 {
            add_ready(&mut f, &mut q, i);
        }
        let mut t = now();
        for ((copies, shown), window) in readings.into_iter().zip(windows) {
            publish(&mut f, t - Duration::SECOND, t);
            let copy = f.sched.s.early_stream_rate(t).unwrap() * 4.0;
            f.sched.set_upload(push::UploadInfo {
                rate: 900_000,
                reading: CapacityReading::Uplink(UplinkReading {
                    capacity: Some((copies + 0.5) * copy / 0.7),
                    queue: false,
                    shown,
                }),
                ..Default::default()
            });
            f.sched.run_push(t, &mut q);
            let stats = f.sched.push_stats();
            assert_eq!(
                (stats.seed_budget, stats.seed_window),
                (0, window),
                "{readings:?}"
            );
            t += push::seed::ALLOC_CHECK_INTERVAL;
        }
    }
}

/// What the uplink meter reads for, the next: the capacity, and the chunks
/// published every 200 ms.
#[derive(Clone, Copy)]
struct Reads {
    metered: f64,
    chunks: u64,
}

/// A reading of so many kB/s of [`publish`]'s stream.
fn reads(kb: f64) -> Reads {
    Reads {
        metered: kb * 1e3,
        chunks: 64,
    }
}

/// One that pays for so many slots of [`publish`]'s stream and half a one.
fn slots(n: usize) -> Reads {
    reads((n as f64 + 0.5) * 102.4 / 0.7)
}

impl Reads {
    fn info(&self) -> push::UploadInfo {
        push::UploadInfo {
            rate: 900_000,
            busy: 1.0,
            reading: uplink(Some(self.metered)),
            ..Default::default()
        }
    }
}

/// A seed of 4 streams whose budget follows the uplink meter's readings, and
/// its neighbours.
struct Metered {
    f: Fixture,
    q: MockQueue,
    t: Time,
    peers: Vec<PeerKey>,
}

impl Metered {
    /// Two neighbours, of which the first takes a copy and the other asks for
    /// nothing; measured first at the reading `kb`.
    fn new(kb: f64) -> Metered {
        let (mut f, mut q, t) = measured_seed(reads(kb).info());
        let peers = vec![f.peers[0], add_ready(&mut f, &mut q, 1)];
        Metered { f, q, t, peers }
    }

    /// So many neighbours, which all ask: measured first at the reading `kb`,
    /// and checked until they take what it pays for.
    fn of(n: usize, kb: f64) -> Metered {
        let mut f = adaptive_seed(4, n.max(1));
        let mut q = MockQueue::default();
        let peers = (0..n).map(|i| add_ready(&mut f, &mut q, i)).collect();
        let t = now();
        let mut m = Metered { f, q, t, peers };
        for _ in 0..20 {
            m.served(reads(kb), Duration::from_millis(20));
        }
        m
    }

    /// The copies the budget pays for and those in effect, and whether it is
    /// cut, after a check at `r`, the neighbours asking for what they lack and
    /// a push written to each holder after `wait`.
    fn served(&mut self, r: Reads, wait: Duration) -> (usize, usize, bool) {
        for &p in &self.peers {
            for s in 0..4 {
                if !subscribed(&self.f, p, usize::from(s)) {
                    ask(&mut self.f, &mut self.q, p, s, self.t);
                }
            }
        }
        for p in holders(&self.f) {
            let announce = Some(Duration::from_millis(20));
            push_to(&mut self.f, p, self.t, self.t + wait, announce);
        }
        let (_, cut) = self.check(r);
        let paid = self.load().copies;
        (paid, self.f.sched.push_stats().seed_copies, cut)
    }

    /// The budget in slots, and whether it is cut, after a check at `r`.
    fn check(&mut self, r: Reads) -> (usize, bool) {
        self.f.sched.set_upload(r.info());
        let next = self.t + push::seed::ALLOC_CHECK_INTERVAL;
        publish_chunks(&mut self.f, r.chunks, self.t, next);
        self.t = next;
        self.f.sched.run_push(next, &mut self.q);
        (self.f.sched.push_stats().seed_budget, self.load().lowered)
    }

    /// All but `n` of the neighbours leave, those without a copy first.
    fn leave(&mut self, n: usize) {
        let held = holders(&self.f);
        self.peers.sort_by_key(|p| !held.contains(p));
        for p in self.peers.drain(n..) {
            let swarm = &self.f.swarm;
            self.f.sched.close_channel(p, swarm, self.t, &mut self.q);
        }
    }

    /// Those that left are back.
    fn back(&mut self) {
        let all = self.f.peers.clone();
        for (i, p) in all.into_iter().enumerate() {
            if !self.peers.contains(&p) {
                self.peers.push(add_ready(&mut self.f, &mut self.q, i));
            }
        }
    }

    fn load(&mut self) -> crate::uplink_meter::node::SeedLoad {
        self.f.sched.seed_load(self.t).unwrap()
    }
}

#[test]
fn a_seeds_load_says_the_copies_its_budget_pays_for() {
    // Measured first, the budget isn't cut, however little it is.
    let mut m = Metered::new(2_000.0);
    let load = m.load();
    let stats = m.f.sched.push_stats();
    // It pays for more than the one neighbour takes.
    assert_eq!((load.copies, load.lowered), (stats.seed_budget / 4, false));
    assert_eq!((load.copies, stats.seed_copies), (3, 1));
    // A copy's rate is what the budget counts of one: a slot's times 4.
    let slots = stats.seed_budget as f64;
    let pays = 2_000_000.0 * 0.7 / (load.copy_rate / 4.0);
    assert!(slots <= pays && slots + 1.0 > pays, "{slots} of {pays}");
    assert!(load.elapsed > push::seed::ALLOC_MEASURE, "{load:?}");
    // Rounded down, one at least.
    for (kb, copies) in [(8_000.0, 13), (1_100.0, 1), (100.0, 1)] {
        let (slots, _) = m.check(reads(kb));
        assert_eq!(m.load().copies, copies, "{kb}: {slots} slots");
        assert_eq!((slots / 4).max(1), copies);
        assert_eq!(m.f.sched.push_stats().seed_copies, 1);
    }
    // Before the budget is measured, the copies in effect: one before the
    // first check too.
    let mut f = adaptive_seed(4, 2);
    let mut q = MockQueue::default();
    assert_eq!(f.sched.seed_load(now()).unwrap().copies, 1);
    let p = ready_channel(&mut f, &mut q);
    f.sched
        .handle_stream_request(p, 0, Bin(0), Bin(0), now(), &mut q)
        .unwrap();
    let t = now() + Duration::from_secs(1);
    publish(&mut f, now(), t);
    f.sched.set_upload(reads(8_000.0).info());
    f.sched.run_push(t, &mut q);
    let stats = f.sched.push_stats();
    assert_eq!((stats.seed_budget, stats.seed_copies), (0, 1));
    assert_eq!(f.sched.seed_load(t).unwrap().copies, 1);
    // A pinned seed, an admitting one and a viewer have none.
    let Metered {
        mut f, mut q, t, ..
    } = m;
    assert!(f.sched.pin_allocation(Some(vec![vec![]; 4]), t, &mut q));
    assert_eq!(f.sched.seed_load(t), None);
    assert_eq!(fixture(hybrid(4)).sched.seed_load(t), None);
    let options = SwarmOptions {
        seed: crate::SeedPolicy {
            allocation: crate::SeedAllocation::Admission,
            qos: crate::SeedQos::ByAllocation,
        },
        ..seed_hybrid(4)
    };
    assert_eq!(fixture(options).sched.seed_load(t), None);
}

#[test]
fn a_fall_of_the_reading_cuts_the_budget_while_it_binds() {
    // Of 11 slots, two copies, one for each neighbour.
    let mut m = Metered::new(1_700.0);
    assert_eq!(m.check(reads(1_700.0)), (11, false));
    // Nothing is cut by less than it takes to lower the budget ...
    assert_eq!(m.check(reads(1_500.0)), (11, false));
    // ... and it is from the first fall on that takes a copy, whatever the
    // reading after, while the neighbour takes all it pays for.
    assert_eq!(m.check(reads(800.0)), (5, true));
    for kb in [800.0, 1_100.0, 700.0, 1_050.0, 900.0] {
        assert!(m.check(reads(kb)).1, "{kb}");
        assert_eq!(m.load().copies, 1);
    }
    // Over two checks in a row of one that pays for more than is taken it is
    // cut no longer.
    assert_eq!(m.check(reads(1_400.0)), (9, true));
    assert_eq!(m.check(reads(1_400.0)), (9, false));
    for kb in [2_000.0, 8_000.0] {
        assert!(!m.check(reads(kb)).1);
    }
    // Nor is it then by a fall that leaves it so.
    assert_eq!(m.check(reads(1_400.0)), (9, false));
    // Bound again in between, it stays cut.
    assert_eq!(m.check(reads(1_000.0)), (6, true));
    for _ in 0..4 {
        assert!(m.check(reads(1_400.0)).1);
        assert!(m.check(reads(1_000.0)).1);
    }
    for (kb, cut) in [(1_400.0, true), (1_400.0, false), (1_000.0, true)] {
        assert_eq!(m.check(reads(kb)).1, cut, "{kb}");
    }
}

#[test]
fn a_fall_of_slots_that_takes_no_copy_cuts_nothing() {
    let wait = Duration::from_millis(20);
    // What the budget pays for, what it is lowered to, and whether a copy of 4
    // slots goes with it.
    for (from, to, cut) in [
        // 1.75 copies to the one and a half that the meter's hold pays for, and
        // to one; what pays for less pays for one.
        (7, 6, false),
        (7, 4, false),
        (7, 1, false),
        // As many of two and more, and one fewer.
        (11, 9, false),
        (15, 13, false),
        (11, 8, false),
        (11, 7, true),
        (11, 1, true),
        (15, 11, true),
        (15, 5, true),
        // From whole ones.
        (8, 7, true),
        (12, 10, true),
        (8, 4, true),
    ] {
        let mut m = Metered::of(6, 100.0);
        for _ in 0..4 {
            m.served(slots(from), wait);
        }
        let paid = from / 4;
        assert_eq!(m.served(slots(from), wait), (paid, paid, false), "{from}");
        // It is lowered either way, and what is pushed if it is cut.
        let left = (to / 4).max(1);
        let got = m.served(slots(to), wait);
        assert_eq!(got, (left, left, cut), "{from} to {to}");
        assert_eq!(m.f.sched.push_stats().seed_budget, to.max(4), "{from}");
        assert_eq!(left < paid, cut);
    }
}

#[test]
fn a_budget_of_one_copy_is_not_cut_however_its_slots_fall() {
    let wait = Duration::from_millis(20);
    let mut m = Metered::of(6, 100.0);
    for n in [7, 5, 7, 4, 1, 7, 6, 7, 5] {
        assert_eq!(m.served(slots(n), wait), (1, 1, false), "{n}");
        assert_eq!(m.served(slots(n), wait), (1, 1, false), "{n}");
    }
    // By steps it is at the one that takes a copy, and then whatever the
    // slots, while it binds.
    for (n, cut) in [
        (15, false),
        (13, false),
        (12, false),
        (11, true),
        (9, true),
        (15, true),
        (13, true),
    ] {
        m.served(slots(n), wait);
        assert_eq!(m.served(slots(n), wait).2, cut, "{n}");
    }
}

#[test]
fn a_cut_budget_that_pays_for_every_neighbour_is_cut_no_longer() {
    // What pays for so many copies and half of one.
    let pays = |copies: usize| reads((copies as f64 + 0.5) * 409.6 / 0.7);
    let wait = Duration::from_millis(20);
    // Cut to fewer copies than there are neighbours, which take them all, it
    // binds. Once there are as few neighbours as those, or none, for two
    // checks it doesn't.
    for (n, copies, left) in [(2, 1, 1), (2, 1, 0), (4, 3, 3), (7, 6, 6), (7, 6, 2)] {
        let mut m = Metered::of(n, 8_000.0);
        assert_eq!(m.served(reads(8_000.0), wait), (13, n, false));
        for _ in 0..4 {
            assert_eq!(m.served(pays(copies), wait), (copies, copies, true));
        }
        m.leave(left);
        let taken = left.clamp(1, copies);
        for cut in [true, false, false] {
            assert_eq!(m.served(pays(copies), wait), (copies, taken, cut), "{left}");
        }
        // Nor is it cut by a fall that still pays for them all.
        for more in [2 * copies, copies] {
            assert_eq!(m.served(pays(more), wait), (more, taken, false));
        }
    }
    // Where they all come back within a check, it stays cut.
    let mut m = Metered::of(6, 8_000.0);
    for _ in 0..4 {
        assert_eq!(m.served(pays(4), wait), (4, 4, true));
    }
    for _ in 0..3 {
        m.leave(3);
        assert_eq!(m.served(pays(4), wait), (4, 3, true));
        m.back();
        assert_eq!(m.served(pays(4), wait), (4, 4, true));
    }
}

#[test]
fn a_cut_lasts_as_long_as_the_neighbours_take_all_that_is_paid_for() {
    // Of six neighbours, which all ask, four take what a reading that fell
    // pays for: it is cut, however long.
    let wait = Duration::from_millis;
    let mut m = Metered::of(6, 8_000.0);
    assert_eq!(m.served(reads(8_000.0), wait(20)), (13, 6, false));
    for _ in 0..30 {
        assert_eq!(m.served(reads(2_600.0), wait(20)), (4, 4, true));
    }
    // Queues that the fall leaves in the runner halve the window under it,
    // with the audience as it was: the budget still pays for fewer copies than
    // there are neighbours, so the cut stands.
    assert_eq!(m.served(reads(2_600.0), wait(600)), (4, 2, true));
    assert_eq!(m.served(reads(2_600.0), wait(600)), (4, 1, true));
    for _ in 0..40 {
        assert!(m.served(reads(2_600.0), wait(20)).2);
    }
    assert_eq!(m.f.sched.push_stats().seed_copies, 4);
    // A further fall lowers it.
    assert_eq!(m.served(reads(1_500.0), wait(20)), (2, 2, true));
}

#[test]
fn a_fall_the_streams_rate_explains_cuts_nothing() {
    // A reading that pays for 9 slots of two copies of a stream of 64 chunks,
    // for 7 of one of 85, and for 5 of one of 107.
    let of = |kb: f64, chunks| Reads {
        chunks,
        ..reads(kb)
    };
    let at = |kb: f64| {
        let mut m = Metered::new(kb);
        let (slots, cut) = m.check(reads(kb));
        assert!(!cut);
        (m, slots)
    };
    let (mut m, slots) = at(1_390.0);
    assert_eq!(slots, 9);
    // The rate's measure takes a check to come up.
    for (chunks, slots) in [(85, 7), (107, 5), (64, 9), (85, 7), (64, 9)] {
        m.check(of(1_390.0, chunks));
        assert_eq!(m.check(of(1_390.0, chunks)), (slots, false), "{chunks}");
    }
    // The reading's own fall then does cut, and so it does beside a rate that
    // falls by less or rises ...
    assert_eq!(m.check(of(1_100.0, 64)), (7, true));
    assert!(at(1_390.0).0.check(of(600.0, 53)).1);
    assert!(at(1_390.0).0.check(of(800.0, 85)).1);
    // ... but not one that the rate it was set at explains, if by two steps
    // and the reading falls by less than it takes to lower the budget ...
    let (mut m, slots) = at(1_290.0);
    assert_eq!(slots, 8);
    m.check(of(1_290.0, 69));
    assert_eq!(m.check(of(1_290.0, 69)), (8, false));
    assert_eq!(m.check(of(1_200.0, 69)), (7, false));
    // ... nor one that the rate takes back.
    assert!(!at(1_390.0).0.check(of(1_000.0, 32)).1);
}

/// A budget measured before an uplink meter starts pays for the copies in effect,
/// uncut, until that meter has been there for as long as one is measured first;
/// its own falls cut it from there.
#[test]
fn another_meter_finds_a_budget_of_the_copies_in_effect() {
    let wait = Duration::from_millis(20);
    let blank = uplink(None);
    let budget = |m: &Metered| m.f.sched.push_stats().seed_budget;
    // Of 13 copies' budget three neighbours take three.
    let mut m = Metered::of(3, 8_000.0);
    assert_eq!((budget(&m), m.load().copies), (54, 13));
    m.f.sched.s.tap.set(true);
    m.f.sched.start_meter(blank, m.t);
    assert_eq!((budget(&m), m.load().copies), (12, 3));
    assert_eq!(m.f.sched.push_stats().seed_copies, 3);
    // The tap gives the cut its cause, and a start that cuts nothing nothing.
    m.f.sched.start_meter(blank, m.t);
    let cuts: Vec<_> = tapped(&mut m.f)
        .into_iter()
        .filter_map(|e| match e.kind {
            TapKind::SeedBudget {
                cause,
                budget,
                copies,
                budget_capacity,
                stream_rate,
                ..
            } => Some((
                cause,
                budget,
                copies,
                budget_capacity.is_some(),
                stream_rate,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(cuts, vec![(crate::BudgetCause::Meter, 12, 3, true, None)]);
    // Nothing it reads counts within the two seconds, whatever it is.
    for r in [slots(40), slots(2)] {
        let mut m = Metered::of(3, 8_000.0);
        m.f.sched.start_meter(blank, m.t);
        assert_eq!(m.served(r, wait), (3, 3, false));
        assert_eq!(budget(&m), 12);
    }
    assert_eq!(m.served(slots(40), wait), (3, 3, false));
    // Over it a reading raises it, with nothing fallen, where by the budget of
    // before it would have cut it ...
    assert_eq!(m.served(slots(14), wait), (3, 3, false));
    assert_eq!(budget(&m), 14);
    let mut before = Metered::of(3, 8_000.0);
    before.leave(2);
    before.back();
    assert_eq!(before.served(slots(14), wait).0, 3);
    // ... and under it lowers it, a cut by what is pushed.
    assert_eq!(m.served(slots(9), wait), (2, 2, true));
    // Nor is another's cut its own.
    m.f.sched.start_meter(blank, m.t);
    assert_eq!((budget(&m), m.load().lowered), (8, false));
    for _ in 0..4 {
        assert_eq!(m.served(slots(9), wait), (2, 2, false));
    }
    // A budget that isn't measured yet, and a relay, have nothing to take.
    let mut f = adaptive_seed(4, 2);
    let mut q = MockQueue::default();
    add_ready(&mut f, &mut q, 0);
    f.sched.start_meter(blank, now());
    assert_eq!(f.sched.seed_load(now()).unwrap().copies, 1);
    let mut f = fixture(hybrid(4));
    f.sched.start_meter(blank, now());
    assert_eq!(f.sched.push_stats().upload_capacity, 0);
}

/// A budget that the busy time's meter finds is measured at the next check, as
/// it reads what the runner measured all along, within an uplink meter's wait or
/// after it; an uplink meter's wait isn't the store rate's, which is over once.
#[test]
fn a_budget_waits_for_an_uplink_meter_alone() {
    let half = Duration::from_millis(500);
    let every = push::seed::ALLOC_CHECK_INTERVAL;
    let (blank, busys) = (uplink(None), CapacityReading::default());
    let slots = |m: &Metered| m.f.sched.push_stats().seed_budget;
    // A check at so many slots of the stream by the busy time's meter, a hint's.
    let busy = |m: &mut Metered, n: usize| {
        m.f.sched.set_upload(push::UploadInfo {
            rate: 900_000,
            hint: Some(((n as f64 + 0.5) * 102_400.0 / 0.7) as u64),
            ..Default::default()
        });
        publish(&mut m.f, m.t, m.t + every);
        m.t += every;
        m.f.sched.run_push(m.t, &mut m.q);
        m.f.sched.push_stats().seed_budget
    };
    let mut m = Metered::of(3, 8_000.0);
    m.f.sched.start_meter(busys, m.t);
    assert_eq!((slots(&m), busy(&mut m, 9)), (12, 9));
    for into in [half, half * 3] {
        m.f.sched.start_meter(blank, m.t);
        if into > every {
            m.check(reads(8_000.0));
            assert!(slots(&m) < 12);
        }
        m.f.sched.start_meter(busys, m.t + half);
        assert_eq!(busy(&mut m, 14), 14);
        assert_eq!(busy(&mut m, 9), 9);
    }
    // Before the first measure it is the store rate's that counts, whatever
    // meters start within it.
    let mut f = adaptive_seed(4, 2);
    let mut q = MockQueue::default();
    add_ready(&mut f, &mut q, 0);
    let mut m = Metered {
        f,
        q,
        t: now(),
        peers: Vec::new(),
    };
    for k in 0..4 {
        m.f.sched.start_meter(blank, m.t + half);
        m.f.sched.start_meter(busys, m.t + every);
        let measured = busy(&mut m, 9) > 0;
        assert_eq!(measured, k >= 2, "{k}");
    }
}

// --- PUSH_READ ---------------------------------------------------------------

/// A hybrid viewer (4 streams, 8 chunks a unit) with PUSH_READs on and
/// `parent` its open parent in streams `0..streams`; `other` is a
/// neighbour. Flushed of what a new channel writes.
fn read_fixture(streams: u16) -> (Fixture, MockQueue, PeerKey, PeerKey) {
    read_fixture_of(4, &(0..streams).collect::<Vec<_>>())
}

/// [`read_fixture`] of `count` streams, whose parent is the open one in
/// `streams`.
fn read_fixture_of(count: usize, streams: &[u16]) -> (Fixture, MockQueue, PeerKey, PeerKey) {
    let mut f = fixture(SwarmOptions {
        chunks_per_signature: 8,
        ..hybrid(count)
    });
    let mut q = MockQueue::default();
    let parent = ready_channel(&mut f, &mut q);
    let other = add_ready(&mut f, &mut q, 1);
    f.sched.set_push_read(true);
    for &s in streams {
        let start = Bin(2 * u64::from(s));
        assert!(f.sched.do_stream_sub(parent, s, start));
        assert_eq!(
            f.sched.handle_stream_open(parent, s, start, now(), &mut q),
            Ok(StreamOpenOutcome::Accepted)
        );
    }
    for p in [parent, other] {
        next_messages(&mut f, p, now());
    }
    (f, q, parent, other)
}

/// `chunk` pushed by `from` in a frame of its own (number `seq`, `body`
/// bytes), read at once at `ms`.
fn pushed_chunk(
    f: &mut Fixture,
    q: &mut MockQueue,
    from: PeerKey,
    chunk: u64,
    seq: u64,
    body: usize,
    ms: i64,
) {
    let at = now() + Duration::from_millis(ms);
    let stamp = Some(strims_base::time::Stamp::from_nanos(1_000_000 * ms));
    let read = crate::FrameRead {
        started: stamp,
        read: stamp,
        len: 4 + body,
    };
    f.sched.begin_frame(FrameMark::new(seq, read));
    f.sched.handle_data(
        from,
        Bin(2 * chunk),
        at,
        Some(at),
        true,
        true,
        at,
        Bin(0),
        q,
    );
}

/// The PUSH_READ `p`'s channel writes at `ms`, if any, riding something
/// else the frame carries (`ride`) or on its own.
fn push_read_of(
    f: &mut Fixture,
    p: PeerKey,
    ms: i64,
    ride: bool,
) -> Option<crate::codec::PushRead> {
    let cfg = f.swarm.reader_config();
    let t = now() + Duration::from_millis(ms);
    let (sched, swarm) = (&mut f.sched, &f.swarm);
    let msgs = written(|cw| sched.write(p, t, swarm, cw, ride).unwrap(), cfg);
    msgs.iter().find_map(|m| match m {
        Message::PushRead(m) => Some(*m),
        _ => None,
    })
}

/// The runner's tick at `ms`.
fn read_tick(f: &mut Fixture, q: &mut MockQueue, ms: i64) {
    let t = now() + Duration::from_millis(ms);
    let Fixture { swarm, sched, .. } = f;
    sched.run(t, swarm, q);
}

/// Whether the runner's tick at `ms` queues `p` for a write.
fn queued_by_tick(f: &mut Fixture, q: &mut MockQueue, p: PeerKey, ms: i64) -> bool {
    q.enqueued.clear();
    read_tick(f, q, ms);
    q.enqueued.iter().any(|&(x, _)| x == p)
}

/// Chunks of unit 0 in streams 0 and 1, and when they come.
const READ_CHUNKS: [(u64, i64); 4] = [(0, 10), (1, 13), (4, 15), (5, 19)];

#[test]
fn a_push_read_rides_a_frame_or_goes_on_its_own_at_the_tick() {
    let (mut f, mut q, parent, other) = read_fixture(2);
    for (seq, &(chunk, ms)) in READ_CHUNKS.iter().enumerate() {
        pushed_chunk(&mut f, &mut q, parent, chunk, seq as u64, 1000, ms);
    }
    // Unit 0 is open: nothing to report, riding or not.
    assert_eq!(push_read_of(&mut f, parent, 20, true), None);
    pushed_chunk(&mut f, &mut q, parent, 8, 4, 1000, 25);
    // It closed, and waits for a frame: not its own.
    assert_eq!(push_read_of(&mut f, parent, 26, false), None);
    let m = push_read_of(&mut f, parent, 27, true).unwrap();
    assert_eq!(m.older, None);
    let u = m.newest;
    assert_eq!((u.bin, u.bytes, u.span), (Bin::new(3, 0), 4 * 1004, 9_000));
    // Nothing more till the tick, and no other peer hears of it.
    pushed_chunk(&mut f, &mut q, parent, 9, 5, 1000, 28);
    pushed_chunk(&mut f, &mut q, parent, 16, 6, 1000, 30);
    pushed_chunk(&mut f, &mut q, parent, 17, 7, 1000, 31);
    assert_eq!(push_read_of(&mut f, parent, 31, true), None);
    assert_eq!(push_read_of(&mut f, other, 31, true), None);
    assert!(queued_by_tick(&mut f, &mut q, parent, 100));
    let m = push_read_of(&mut f, parent, 100, false).unwrap();
    assert_eq!((m.older, m.newest.bin), (None, Bin::new(3, 1)));
    // Unit 2 is open till a tick passes without a frame of it: then it
    // goes, alone.
    assert_eq!(push_read_of(&mut f, parent, 150, true), None);
    assert!(queued_by_tick(&mut f, &mut q, parent, 200));
    let m = push_read_of(&mut f, parent, 200, false).unwrap();
    assert_eq!((m.older, m.newest.bin), (None, Bin::new(3, 2)));
    // With nothing to report the tick queues no one.
    assert!(!queued_by_tick(&mut f, &mut q, parent, 300));
    assert_eq!(push_read_of(&mut f, parent, 300, true), None);
}

/// The units one frame brought aren't reported: the tick queues their peer
/// for none of them, and no message rides a frame. A relay of two streams
/// that never meet in a unit is one parent of such.
#[test]
fn units_of_one_frame_queue_no_one_and_go_nowhere() {
    // Of 16 streams and 8 chunks a unit, streams 0 and 8 have no unit in
    // common.
    let (mut f, mut q, parent, _) = read_fixture_of(16, &[0, 8]);
    for (seq, chunk) in [0, 8, 16, 24, 32, 40].into_iter().enumerate() {
        let ms = 10 + 90 * seq as i64;
        pushed_chunk(&mut f, &mut q, parent, chunk, seq as u64, 1000, ms);
        assert!(!queued_by_tick(&mut f, &mut q, parent, ms + 1));
        assert_eq!(push_read_of(&mut f, parent, ms + 2, true), None);
    }
    assert!(!queued_by_tick(&mut f, &mut q, parent, 900));
    assert_eq!(push_read_of(&mut f, parent, 901, true), None);
    // Streams 0 and 1 of it share the units: their frames are two.
    let (mut f, mut q, parent, _) = read_fixture_of(16, &[0, 1]);
    for (seq, (chunk, ms)) in [(0, 10), (1, 13), (16, 40)].into_iter().enumerate() {
        pushed_chunk(&mut f, &mut q, parent, chunk, seq as u64, 1000, ms);
    }
    assert!(queued_by_tick(&mut f, &mut q, parent, 100));
    let u = push_read_of(&mut f, parent, 101, false).unwrap().newest;
    assert_eq!((u.bin, u.bytes, u.span), (Bin::new(3, 0), 2 * 1004, 3_000));
}

#[test]
fn a_peer_that_pushes_under_two_streams_is_told_nothing() {
    let (mut f, mut q, parent, _) = read_fixture(1);
    for (i, &(chunk, ms)) in [(0, 10), (4, 12), (8, 20), (12, 22)].iter().enumerate() {
        pushed_chunk(&mut f, &mut q, parent, chunk, i as u64, 1000, ms);
    }
    for ms in [30, 100, 200, 300] {
        read_tick(&mut f, &mut q, ms);
        assert_eq!(push_read_of(&mut f, parent, ms, true), None);
    }
    // What closed meanwhile isn't kept for the second stream.
    assert!(f.sched.do_stream_sub(parent, 1, Bin(2)));
    let opened = f.sched.handle_stream_open(parent, 1, Bin(2), now(), &mut q);
    assert_eq!(opened, Ok(StreamOpenOutcome::Accepted));
    next_messages(&mut f, parent, now() + Duration::from_millis(305));
    assert_eq!(push_read_of(&mut f, parent, 310, true), None);
    // Its pushes count from then on.
    let later = [(16, 410), (17, 412), (24, 420), (25, 421)];
    for (i, &(chunk, ms)) in later.iter().enumerate() {
        pushed_chunk(&mut f, &mut q, parent, chunk, 10 + i as u64, 1000, ms);
    }
    let m = push_read_of(&mut f, parent, 422, true).unwrap();
    assert_eq!((m.older, m.newest.bin), (None, Bin::new(3, 2)));
}

#[test]
fn a_unit_counts_its_parents_pushes_and_no_other_data() {
    let (mut f, mut q, parent, other) = read_fixture(2);
    // A neighbour that isn't the streams' parent, and a stream it isn't
    // the parent of.
    pushed_chunk(&mut f, &mut q, other, 0, 1, 1000, 1);
    pushed_chunk(&mut f, &mut q, parent, 2, 2, 1000, 2);
    // An answer to a request of ours.
    let asked = Bin(2);
    f.sched.channels[&parent].request_times.set(asked, now());
    pushed_chunk(&mut f, &mut q, parent, 1, 3, 1000, 3);
    // Two pushes of unit 0 in one frame: it counts once.
    pushed_chunk(&mut f, &mut q, parent, 4, 4, 1000, 4);
    pushed_chunk(&mut f, &mut q, parent, 5, 4, 1000, 4);
    pushed_chunk(&mut f, &mut q, parent, 0, 5, 1000, 7);
    pushed_chunk(&mut f, &mut q, parent, 8, 6, 1000, 9);
    let u = push_read_of(&mut f, parent, 10, true).unwrap().newest;
    assert_eq!((u.bin, u.bytes, u.span), (Bin::new(3, 0), 2 * 1004, 3_000));
}

/// The meter log's data that may have been pushed: any chunk we have no request
/// open for with its sender, and a parent's whether or not we have, as a push
/// that comes after we asked the parent for it is; chunk by chunk.
#[test]
fn data_that_may_have_been_pushed_is_told_chunk_by_chunk() {
    let (mut f, _, parent, other) = read_fixture(2);
    let of = |f: &Fixture, peer, bin, len| -> Vec<(Stream, u32, bool, bool)> {
        f.sched
            .maybe_pushed(peer, bin, len)
            .map(|c| (c.stream, c.bytes, c.requested, c.parent))
            .collect()
    };
    assert_eq!(of(&f, parent, Bin(0), 1024), [(0, 1024, false, true)]);
    assert_eq!(of(&f, other, Bin(0), 1024), [(0, 1024, false, false)]);
    // Chunks 0 to 3, of which the parent has streams 0 and 1, the last two
    // chunks' data cut short.
    assert_eq!(
        of(&f, parent, Bin(3), 2 * 1024 + 100),
        [
            (0, 1024, false, true),
            (1, 1024, false, true),
            (2, 100, false, false),
            (3, 0, false, false),
        ]
    );
    // Asked of the parent after a miss: its data may still be the late push.
    f.sched.channels[&parent].request_times.set(Bin(2), now());
    assert_eq!(of(&f, parent, Bin(2), 1024), [(1, 1024, true, true)]);
    // A bin's later chunks are looked at too.
    assert_eq!(
        of(&f, parent, Bin(1), 2048),
        [(0, 1024, false, true), (1, 1024, true, true)]
    );
    // Asked of a neighbour that is no parent: its answer.
    f.sched.channels[&other].request_times.set(Bin(2), now());
    assert_eq!(of(&f, other, Bin(1), 2048), [(0, 1024, false, false)]);
    // A stream asked of a neighbour and not yet open: from its start on it is
    // the parent, before it not.
    assert!(f.sched.do_stream_sub(other, 0, Bin(8)));
    assert_eq!(of(&f, other, Bin(8), 1024), [(0, 1024, false, true)]);
    assert_eq!(of(&f, other, Bin(0), 1024), [(0, 1024, false, false)]);
}

#[test]
fn with_push_reads_off_nothing_is_recorded() {
    let (mut f, mut q, parent, _) = read_fixture(2);
    f.sched.set_push_read(false);
    for (seq, &(chunk, ms)) in READ_CHUNKS.iter().enumerate() {
        pushed_chunk(&mut f, &mut q, parent, chunk, seq as u64, 1000, ms);
    }
    pushed_chunk(&mut f, &mut q, parent, 8, 4, 1000, 25);
    read_tick(&mut f, &mut q, 100);
    assert_eq!(push_read_of(&mut f, parent, 100, true), None);
    f.sched.note_pushed_bytes(parent, Bin(2), 1500, now());
    let c = &mut f.sched.channels[&parent];
    assert!(c.push_reads().is_none());
    assert!(!c.pushed_to);
}

#[test]
fn a_push_read_is_taken_only_from_whom_we_push_to() {
    use crate::codec::{PushRead, PushReadUnit};
    use crate::push_read::PushReadOutcome;
    let (mut f, mut q, parent, other) = read_fixture(2);
    let claim = |n| PushRead {
        older: None,
        newest: PushReadUnit {
            bin: Bin::new(3, n),
            bytes: 1_000_000,
            span: 9_000,
        },
    };
    let t = now() + Duration::from_millis(50);
    let report = |f: &mut Fixture, n| f.sched.handle_push_read(other, &claim(n), t);
    // It takes nothing from us.
    assert_eq!(report(&mut f, 0), PushReadOutcome::Refused);
    assert_eq!(
        f.sched.handle_push_read(parent, &claim(0), t),
        PushReadOutcome::Refused
    );
    // A subscriber we pushed nothing to yet claims units we don't know.
    let streams = &mut f.sched.s.streams;
    streams[0].add_subscriber(other, Bin(0), false, now());
    assert_eq!(report(&mut f, 0), PushReadOutcome::Ignored);
    // What we pushed is what a claim may reach.
    for (chunk, bytes) in [(0, 1500), (1, 1500), (8, 1500)] {
        f.sched
            .note_pushed_bytes(other, Bin(2 * chunk), bytes, now());
    }
    let PushReadOutcome::Taken([Some(u), None]) = report(&mut f, 0) else {
        panic!("not taken");
    };
    assert_eq!((u.bin, u.bytes), (Bin::new(3, 0), 3000));
    // Claims it keeps making are heard for a while after it left: a
    // report may be on its way.
    assert!(f.sched.s.streams[0].remove_subscriber(other));
    assert_eq!(report(&mut f, 0), PushReadOutcome::Ignored);
    let PushReadOutcome::Taken([Some(u), None]) = report(&mut f, 1) else {
        panic!("not taken");
    };
    assert_eq!((u.bin, u.bytes), (Bin::new(3, 1), 1500));
    // A restarted stream's channel knows none of it, and isn't a stranger.
    f.sched.reset(t, &mut q);
    f.sched.handle_handshake(other, 1 << 16);
    assert_eq!(report(&mut f, 1), PushReadOutcome::Ignored);
    // Nor a closed channel's peer.
    f.sched.close_channel(other, &f.swarm, t, &mut q);
    assert_eq!(report(&mut f, 1), PushReadOutcome::Ignored);
    // With PUSH_READs off none is looked at.
    f.sched.set_push_read(false);
    assert_eq!(
        f.sched.handle_push_read(parent, &claim(0), t),
        PushReadOutcome::Ignored
    );
}
