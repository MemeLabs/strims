// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Seed stripe allocator and holder accountability (`seed.rs`).
//!
//! Packs stripes onto the fewest low-base-RTT, proven-honest holders while
//! enforcing per-holder link caps, fast dead-holder eviction, silent-holder
//! barring, and self-consistent `ANNOUNCE` report verification.

use std::collections::{BTreeMap, BTreeSet};

use strims_base::time::{Duration, Time};
use strims_binmap::Bin;

use crate::codec::{Announce, Delays, Stream};
use crate::loop_meter::{CongestionLevel, PeerLinkInfo};
use crate::runner::PeerKey;
use crate::swarm_controller::flow::wire::PeerTier;

/// How often the seed reconciles its stripe allocation and holder health.
pub const RECONCILE_INTERVAL: Duration = Duration::from_millis(200);
/// How long an abruptly silent or stalled holder is tolerated before eviction.
const DEAD_HOLDER_EVICT: Duration = Duration::from_millis(600);
/// Own-observation timeout for a holder to announce a pushed chunk.
const ANNOUNCE_TIMEOUT: Duration = Duration::from_millis(2500);
/// Consecutive silent checks before barring a holder.
const SILENT_BAR_CHECKS: u8 = 3;
/// Base bar duration (doubles per consecutive bar, capped at 120 s) — long
/// enough that a caught withholder cannot return while its neighbours are still
/// in zero-delivery prune backoff.
const BASE_BAR: Duration = Duration::from_secs(30);
const MAX_BAR: Duration = Duration::from_secs(120);
/// How long a holder's link must stay clear before relaxing its per-link cap.
const SPILL_RECOVER: Duration = Duration::from_secs(8);
/// Interval between asking neighbours for `ANNOUNCE` reports.
const REPORT_ASK_INTERVAL: Duration = Duration::from_secs(2);
/// Bucket span for aggregating reporter votes.
const REPORT_BUCKET: Duration = Duration::from_secs(6);
/// Minimum distinct reporters required before barring a holder via reports.
const REPORT_QUORUM: usize = 2;
/// Share of the latest reporters whose served votes make a holder a hub,
/// whose streams other holders' requests and sheds leave alone.
const HUB_SHARE: f64 = 0.5;
/// Minimum expected pushes reported by a reporter to count as a positive serving vote.
const MIN_REPORTED_SERVED: u64 = 8;
/// Minimum expected pushes reported by a reporter to count as a partial-failure vote.
const MIN_REPORTED_FAILED: u64 = 6;
/// Minimum zero-delivery misses from one reporter to count as a withholding vote
/// (matches child two-speed zero-delivery prune threshold).
const MIN_ZERO_DELIVERY_MISSES: u64 = 2;
/// Delivery hit share below which a reporter votes that the holder failed to serve.
const UNSERVED_SHARE: f64 = 0.40;
/// Delivery hit share above which a reporter votes that the holder served well.
const SERVED_SHARE: f64 = 0.70;
/// Maximum jitter tolerated in reporter delay self-consistency check.
const REPORT_JITTER: Duration = Duration::from_millis(100);
/// Minimum repair delay past hits required when a reporter claims mostly misses.
const REPAIR_DELAY_MARGIN: Duration = Duration::from_millis(40);
/// Consecutive clean checks required before trusting reports against a holder.
const KEPT_CHECKS: u8 = 3;
/// Hysteresis margin for replacing a holder with a nearer peer.
const NEAR_MARGIN: Duration = Duration::from_millis(25);
const NEAR_RATIO: f64 = 0.75;
/// Minimum holder tenure before RTT-based displacement is allowed.
const DISPLACE_TENURE: Duration = Duration::from_secs(4);
/// Maximum streams packed onto one holder before rebalancing to another
/// eligible peer when at slot budget (larger swarms cap lower so single-holder
/// fanout stays within one viewer's uplink).
const PACK_STREAMS_SMALL: usize = 8;
const PACK_STREAMS_LARGE: usize = 4;
const LARGE_SWARM_PEERS: usize = 20;
/// Maximum entries accepted per `ANNOUNCE` message from one reporter.
const MAX_ENTRIES_PER_REPORT: usize = 64;

/// A reporter's tallied observations about one subject holder.
#[derive(Clone, Copy, Debug, Default)]
struct SubjectTally {
    hits: u64,
    late: u64,
    misses: u64,
    hit_delays: Delays,
    repair_delays: Delays,
}

impl SubjectTally {
    fn total(&self) -> u64 {
        self.hits
            .saturating_add(self.late)
            .saturating_add(self.misses)
    }

    fn hit_share(&self) -> f64 {
        let tot = self.total();
        if tot == 0 {
            1.0
        } else {
            self.hits.saturating_add(self.late) as f64 / tot as f64
        }
    }
}

/// Per-peer seed tracking record.
#[derive(Debug)]
struct SeedPeer {
    base_rtt: Option<Duration>,
    is_dc: bool,
    barred_until: Time,
    bar_count: u32,
    /// Sampled chunk pushed to this peer to verify it announces what it receives.
    sample_chunk: Option<(Bin, Time)>,
    silent_checks: u8,
    /// Per-link stripe cap when this holder's individual connection bottlenecks.
    link_cap: Option<usize>,
    link_clear_since: Time,
    stalled_since: Time,
    /// Whether our own pushes to this peer kept up on the latest checks.
    kept_streak: u8,
    stale_drops_since_check: u32,
    /// When we last asked this peer for `ANNOUNCE` reports.
    last_report_ask: Time,
    /// When this peer became a subscriber of each stream (chunk tenure floor).
    tenure_bin: BTreeMap<Stream, Bin>,
    /// Reporter's own per-stream first-copy delays (current bucket).
    own_delays: BTreeMap<Stream, Delays>,
    /// Reporter's observations about subjects (`subject_peer_key -> tally`) in
    /// the current and previous [`REPORT_BUCKET`]s (2-bucket sliding window so
    /// proven relayers and withholder votes do not drop at bucket boundaries).
    reports_about: BTreeMap<PeerKey, SubjectTally>,
    prev_reports_about: BTreeMap<PeerKey, SubjectTally>,
    report_bucket_start: Time,
    /// Latest verdict from peers: `(served_votes, failed_votes)`.
    served_votes: usize,
    failed_votes: usize,
    /// Streams currently subscribed from us.
    streams: BTreeSet<Stream>,
    /// First time this peer subscribed as a holder.
    holder_since: Time,
}

impl SeedPeer {
    fn new() -> SeedPeer {
        SeedPeer {
            base_rtt: None,
            is_dc: false,
            barred_until: Time::NIL,
            bar_count: 0,
            sample_chunk: None,
            silent_checks: 0,
            link_cap: None,
            link_clear_since: Time::NIL,
            stalled_since: Time::NIL,
            kept_streak: KEPT_CHECKS,
            stale_drops_since_check: 0,
            last_report_ask: Time::NIL,
            tenure_bin: BTreeMap::new(),
            own_delays: BTreeMap::new(),
            reports_about: BTreeMap::new(),
            prev_reports_about: BTreeMap::new(),
            report_bucket_start: Time::NIL,
            served_votes: 0,
            failed_votes: 0,
            streams: BTreeSet::new(),
            holder_since: Time::NIL,
        }
    }

    fn is_barred(&self, now: Time) -> bool {
        !self.barred_until.is_nil() && now < self.barred_until
    }

    fn bar(&mut self, now: Time) {
        self.bar_count = self.bar_count.saturating_add(1).min(4);
        let mult = 1i64 << (self.bar_count - 1);
        let dur = (BASE_BAR * mult).min(MAX_BAR);
        self.barred_until = now + dur;
        self.silent_checks = 0;
        self.sample_chunk = None;
    }

    fn is_hub(&self, hub_votes: usize) -> bool {
        self.served_votes >= hub_votes && self.served_votes > self.failed_votes
    }

    fn effective_cap(&self, stream_count: usize) -> usize {
        self.link_cap
            .map_or(stream_count, |c| c.clamp(1, stream_count))
    }

    fn rank_key(&self) -> (u8, u8, u8, i64) {
        // Lower tuple is better: never-barred first, proven relayer next, TCP
        // ahead of WebRTC DataChannel, then lowest base RTT.
        let barred_history = u8::from(self.bar_count > 0);
        let proven_tier =
            if self.served_votes >= REPORT_QUORUM && self.served_votes > self.failed_votes {
                0
            } else {
                1
            };
        let rtt_us = self.base_rtt.map_or(i64::MAX / 2, |d| d.as_micros().max(0));
        (barred_history, proven_tier, u8::from(self.is_dc), rtt_us)
    }
}

/// Actions emitted by [`SeedAllocator::reconcile`].
#[derive(Debug, Default)]
pub(crate) struct SeedActions {
    /// Subscriptions to close (`STREAM_CLOSE`).
    pub(crate) close: Vec<(PeerKey, Stream)>,
    /// Peers to ask for `ANNOUNCE` reports.
    pub(crate) ask_reports: Vec<PeerKey>,
}

/// Seed stripe allocator for one seeded swarm.
#[derive(Debug)]
pub(crate) struct SeedAllocator {
    stream_count: usize,
    peers: BTreeMap<PeerKey, SeedPeer>,
    /// Subscribers per stream.
    stream_subs: Vec<BTreeSet<PeerKey>>,
    last_reconcile: Time,
    /// Served votes that make a holder a hub ([`HUB_SHARE`]).
    hub_votes: usize,
}

impl SeedAllocator {
    pub(crate) fn new(stream_count: usize) -> SeedAllocator {
        let sc = stream_count.max(1);
        SeedAllocator {
            stream_count: sc,
            peers: BTreeMap::new(),
            stream_subs: vec![BTreeSet::new(); sc],
            last_reconcile: Time::NIL,
            hub_votes: usize::MAX,
        }
    }

    pub(crate) fn reset(&mut self) {
        for sp in self.peers.values_mut() {
            sp.streams.clear();
            sp.tenure_bin.clear();
            sp.sample_chunk = None;
            sp.silent_checks = 0;
            sp.holder_since = Time::NIL;
            sp.own_delays.clear();
            sp.reports_about.clear();
            sp.prev_reports_about.clear();
            sp.report_bucket_start = Time::NIL;
            sp.last_report_ask = Time::NIL;
            sp.served_votes = 0;
            sp.failed_votes = 0;
        }
        for set in &mut self.stream_subs {
            set.clear();
        }
        self.hub_votes = usize::MAX;
    }

    pub(crate) fn add_peer(&mut self, peer: PeerKey) {
        self.peers.entry(peer).or_insert_with(SeedPeer::new);
    }

    pub(crate) fn remove_peer(&mut self, peer: PeerKey) {
        self.peers.remove(&peer);
        for set in &mut self.stream_subs {
            set.remove(&peer);
        }
        for sp in self.peers.values_mut() {
            sp.reports_about.remove(&peer);
            sp.prev_reports_about.remove(&peer);
        }
    }

    pub(crate) fn note_rtt(&mut self, peer: PeerKey, rtt: Duration) {
        if let Some(sp) = self.peers.get_mut(&peer) {
            sp.base_rtt = Some(sp.base_rtt.map_or(rtt, |b| b.min(rtt)));
        }
    }

    pub(crate) fn note_push_written(&mut self, peer: PeerKey, chunk: Bin, now: Time) {
        if let Some(sp) = self.peers.get_mut(&peer)
            && sp.sample_chunk.is_none()
            && !sp.streams.is_empty()
        {
            sp.sample_chunk = Some((chunk, now));
        }
    }

    pub(crate) fn note_stale_drop(&mut self, peer: PeerKey) {
        if let Some(sp) = self.peers.get_mut(&peer) {
            sp.stale_drops_since_check = sp.stale_drops_since_check.saturating_add(1);
        }
    }

    pub(crate) fn note_peer_have(&mut self, peer: PeerKey, bin: Bin) {
        if let Some(sp) = self.peers.get_mut(&peer)
            && let Some((sample, _)) = sp.sample_chunk
            && bin.contains(sample)
        {
            sp.sample_chunk = None;
            sp.silent_checks = 0;
        }
    }

    pub(crate) fn note_stream_cancel(&mut self, peer: PeerKey, stream: Stream) {
        let idx = usize::from(stream);
        if let Some(set) = self.stream_subs.get_mut(idx) {
            set.remove(&peer);
        }
        if let Some(sp) = self.peers.get_mut(&peer) {
            sp.streams.remove(&stream);
            sp.tenure_bin.remove(&stream);
            if sp.streams.is_empty() {
                sp.holder_since = Time::NIL;
            }
        }
    }

    /// Total active stream subscriptions across all holders.
    pub(crate) fn total_slots(&self) -> usize {
        self.stream_subs.iter().map(BTreeSet::len).sum()
    }

    /// Number of streams pushed to `peer`.
    pub(crate) fn peer_stream_count(&self, peer: PeerKey) -> usize {
        self.peers.get(&peer).map_or(0, |sp| sp.streams.len())
    }

    /// Whether `peer` is currently barred by the seed.
    pub(crate) fn is_barred(&self, peer: PeerKey, now: Time) -> bool {
        self.peers.get(&peer).is_some_and(|sp| sp.is_barred(now))
    }

    /// Decides whether to admit a `STREAM_REQUEST` for `(peer, stream)` from `bin`.
    ///
    /// Returns `(accepted, optional_displaced_peer)` so make-before-break
    /// replacement can close an inferior subscriber only when needed.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_request(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        bin: Bin,
        now: Time,
        tier: PeerTier,
        link: Option<PeerLinkInfo>,
        stream_cost_bps: f64,
        slot_budget: usize,
    ) -> (bool, Option<PeerKey>) {
        let idx = usize::from(stream);
        if idx >= self.stream_count {
            return (false, None);
        }
        let sp = self.peers.entry(peer).or_insert_with(SeedPeer::new);
        if let Some(l) = link {
            sp.is_dc = l.kind == crate::meter_log::MeterLinkKind::DataChannel;
            if let Some(b) = l.base_rtt {
                sp.base_rtt = Some(sp.base_rtt.map_or(b, |prev| prev.min(b)));
            }
        }
        let peer_is_dc = sp.is_dc;

        // Reject barred, defector, or genuinely stalled peers (echo silent or
        // stalled below high-rate delivery of projected assigned streams).
        let projected_bps = (sp.streams.len() + 1) as f64 * stream_cost_bps;
        let live_high_rate = link.is_some_and(|l| {
            l.echo_age < DEAD_HOLDER_EVICT * 2
                && projected_bps > 0.0
                && l.delivered_bps >= projected_bps * 0.65
                && l.delivered_bps >= 500_000.0
        });
        let peer_stalled = link.is_some_and(|l| l.stalled) && !live_high_rate;
        if sp.is_barred(now) || tier == PeerTier::Defector || peer_stalled {
            return (false, None);
        }

        // Repeat request from an existing subscriber stays accepted.
        if sp.streams.contains(&stream) {
            return (true, None);
        }
        let cap = sp.effective_cap(self.stream_count);
        let peer_streams = sp.streams.len();

        let min_slots = self.stream_count;
        let budget = slot_budget.max(min_slots);
        let cur_total = self.total_slots();
        let cur_stream_subs = self.stream_subs.get(idx).map_or(0, BTreeSet::len);

        // Rule 1: Always cover an unpushed stream immediately (never let an
        // individual link cap leave a stream with zero holders).
        if cur_stream_subs == 0 {
            self.admit(peer, stream, bin, now);
            return (true, None);
        }

        // Respect per-holder individual link cap for additional copies.
        if peer_streams >= cap {
            return (false, None);
        }

        // Rule 2: Room under slot budget? Admit while keeping per-stream copy
        // counts balanced (never more than `target_copies` when budget is an
        // exact multiple of `stream_count`, or `target_copies + 1` with fractional
        // remainder, and never more than 1 copy ahead of the least-covered stream).
        if cur_total < budget {
            let min_cov = self
                .stream_subs
                .iter()
                .map(BTreeSet::len)
                .min()
                .unwrap_or(0);
            let target_copies = budget / self.stream_count;
            let has_remainder = !budget.is_multiple_of(self.stream_count);
            let stream_max = target_copies + usize::from(has_remainder);
            if cur_stream_subs < stream_max && cur_stream_subs <= min_cov {
                self.admit(peer, stream, bin, now);
                return (true, None);
            }
            if cur_stream_subs < target_copies {
                self.admit(peer, stream, bin, now);
                return (true, None);
            }
        }

        // Rule 3: At budget — rebalance from an overloaded holder (> pack_cap)
        // only when `peer` is at least as proven as the holder (never letting
        // an unproven/freerider peer steal from a proven relayer, a non-hub
        // from a hub, and never letting a DataChannel browser displace a TCP
        // holder).
        let pack_cap = if self.peers.len() >= LARGE_SWARM_PEERS {
            PACK_STREAMS_LARGE
        } else {
            PACK_STREAMS_SMALL
        };
        let my_rank = self.peers.get(&peer).map_or(
            (0, 1, u8::from(peer_is_dc), i64::MAX / 2),
            SeedPeer::rank_key,
        );
        let hub_votes = self.hub_votes;
        let my_hub = self.peers.get(&peer).is_some_and(|sp| sp.is_hub(hub_votes));
        let overloaded = (peer_streams < pack_cap)
            .then(|| {
                self.stream_subs.get(idx).and_then(|subs| {
                    subs.iter()
                        .copied()
                        .filter_map(|p| {
                            let sp = self.peers.get(&p)?;
                            let rk = sp.rank_key();
                            (sp.streams.len() > pack_cap
                                && (my_hub || !sp.is_hub(hub_votes))
                                && sp.streams.len() > peer_streams + 1
                                && my_rank.0 <= rk.0
                                && my_rank.1 <= rk.1
                                && (!peer_is_dc || sp.is_dc))
                                .then_some((sp.streams.len(), rk, p))
                        })
                        .max_by_key(|&(cnt, rk, _)| (cnt, rk))
                        .map(|(_, _, p)| p)
                })
            })
            .flatten();
        if let Some(old_peer) = overloaded {
            self.admit(peer, stream, bin, now);
            self.note_stream_cancel(old_peer, stream);
            return (true, Some(old_peer));
        }

        let worst = self.stream_subs.get(idx).and_then(|subs| {
            subs.iter()
                .copied()
                .filter_map(|p| {
                    let sp = self.peers.get(&p)?;
                    (my_hub || !sp.is_hub(hub_votes)).then(|| (p, sp.rank_key()))
                })
                .max_by_key(|&(_, rk)| rk)
        });
        if let Some((worst_peer, worst_rank)) = worst {
            let tenured = self.peers.get(&worst_peer).is_some_and(|sp| {
                !sp.holder_since.is_nil() && now - sp.holder_since >= DISPLACE_TENURE
            });
            let clearly_better = if my_rank.0 < worst_rank.0
                || (my_rank.0 == worst_rank.0 && my_rank.1 < worst_rank.1)
                || (my_rank.0 == worst_rank.0
                    && my_rank.1 == worst_rank.1
                    && my_rank.2 < worst_rank.2)
            {
                true
            } else if tenured
                && my_rank.0 == worst_rank.0
                && my_rank.1 == worst_rank.1
                && my_rank.2 == worst_rank.2
                && worst_rank.3 < i64::MAX / 2
            {
                let diff = worst_rank.3 - my_rank.3;
                let ratio_ok = (my_rank.3 as f64) <= (worst_rank.3 as f64) * NEAR_RATIO;
                diff >= NEAR_MARGIN.as_micros() && ratio_ok
            } else {
                false
            };
            if clearly_better {
                self.admit(peer, stream, bin, now);
                self.note_stream_cancel(worst_peer, stream);
                return (true, Some(worst_peer));
            }
        }

        (false, None)
    }

    fn admit(&mut self, peer: PeerKey, stream: Stream, bin: Bin, now: Time) {
        let idx = usize::from(stream);
        if let Some(set) = self.stream_subs.get_mut(idx) {
            set.insert(peer);
        }
        let sp = self.peers.entry(peer).or_insert_with(SeedPeer::new);
        if sp.holder_since.is_nil() {
            sp.holder_since = now;
        }
        sp.streams.insert(stream);
        sp.tenure_bin.insert(stream, bin);
    }

    /// Processes an incoming `ANNOUNCE` report from `reporter`.
    pub(crate) fn on_announce(
        &mut self,
        reporter: PeerKey,
        announce: &Announce<'_>,
        now: Time,
        reporter_tier: PeerTier,
        id_to_peer: &BTreeMap<Vec<u8>, PeerKey>,
    ) {
        // Ignore reports from silent/defector peers.
        if reporter_tier == PeerTier::Defector {
            return;
        }
        // Rotate reporter's 2-bucket window if aged out.
        let r_entry = self.peers.entry(reporter).or_insert_with(SeedPeer::new);
        if r_entry.report_bucket_start.is_nil() {
            r_entry.report_bucket_start = now;
        } else {
            let age = now - r_entry.report_bucket_start;
            if age >= REPORT_BUCKET * 2 {
                r_entry.own_delays.clear();
                r_entry.reports_about.clear();
                r_entry.prev_reports_about.clear();
                r_entry.report_bucket_start = now;
            } else if age >= REPORT_BUCKET {
                r_entry.own_delays.clear();
                r_entry.prev_reports_about = std::mem::take(&mut r_entry.reports_about);
                r_entry.report_bucket_start = now;
            }
        }
        for item in announce.streams() {
            if usize::from(item.stream) < self.stream_count {
                let d = r_entry.own_delays.entry(item.stream).or_default();
                d.add(item.first);
            }
        }
        let own_delays = r_entry.own_delays.clone();

        // Validate and tally entries about our holders.
        let mut parsed = Vec::new();
        for entry in announce.iter().take(MAX_ENTRIES_PER_REPORT) {
            if usize::from(entry.stream) >= self.stream_count {
                continue;
            }
            let Some(&subject) = id_to_peer.get(entry.parent) else {
                continue;
            };
            // Rule 1: No self-reports, and subject must actually hold this stream from us,
            // while reporter does NOT take this stream directly from us.
            if subject == reporter {
                continue;
            }
            let reporter_takes = self
                .peers
                .get(&reporter)
                .is_some_and(|p| p.streams.contains(&entry.stream));
            if reporter_takes {
                continue;
            }
            let subject_tenure = self
                .peers
                .get(&subject)
                .and_then(|p| p.tenure_bin.get(&entry.stream).copied());
            let Some(tenure) = subject_tenure else {
                continue;
            };

            // Rule 2: Self-consistency of reporter's own delays vs claimed hit/repair delays.
            if entry.hits > 0
                && let Some(hit_mean) = entry.hit_delays.mean()
            {
                if let Some(own) = own_delays.get(&entry.stream)
                    && let Some(own_mean) = own.mean()
                    && own_mean + (REPORT_JITTER.as_millis() as f64) < hit_mean
                {
                    continue;
                }
                if entry.misses > entry.hits
                    && let Some(rep_mean) = entry.repairs.mean()
                    && rep_mean < hit_mean + REPAIR_DELAY_MARGIN.as_millis() as f64
                {
                    continue;
                }
            }

            // Rule 3: Only count misses at or past subject's tenure start.
            let count_misses = entry.misses > 0 && entry.oldest_miss.is_some_and(|om| om >= tenure);
            let misses = if count_misses { entry.misses } else { 0 };
            let late = if count_misses || entry.misses == 0 {
                entry.late
            } else {
                0
            };
            parsed.push((
                subject,
                entry.hits,
                late,
                misses,
                entry.hit_delays,
                entry.repairs,
            ));
        }

        if let Some(r_entry) = self.peers.get_mut(&reporter) {
            for (subject, hits, late, misses, hit_delays, repair_delays) in parsed {
                let t = r_entry.reports_about.entry(subject).or_default();
                t.hits = t.hits.saturating_add(hits);
                t.late = t.late.saturating_add(late);
                t.misses = t.misses.saturating_add(misses);
                t.hit_delays.add(hit_delays);
                t.repair_delays.add(repair_delays);
            }
        }
    }

    /// Periodic reconciliation: evicts dead/silent/barred holders, updates
    /// per-holder link caps, enforces slot budget, and requests reports.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reconcile(
        &mut self,
        now: Time,
        slot_budget: usize,
        stream_cost_bps: f64,
        congestion: CongestionLevel,
        shared_queue: Option<Duration>,
        peer_tier: impl Fn(PeerKey) -> PeerTier,
        peer_link: impl Fn(PeerKey) -> Option<PeerLinkInfo>,
        peer_has_handshake: impl Fn(PeerKey) -> bool,
    ) -> SeedActions {
        let own_uplink_clear = congestion == CongestionLevel::Clear
            && shared_queue.is_none_or(|q| q < Duration::from_millis(30));
        let mut actions = SeedActions::default();
        if !self.last_reconcile.is_nil() && now - self.last_reconcile < RECONCILE_INTERVAL {
            return actions;
        }
        self.last_reconcile = now;

        // 1. Aggregate reporter votes across current + previous rolling buckets.
        let mut votes: BTreeMap<PeerKey, (usize, usize)> = BTreeMap::new();
        let mut reporters = 0usize;
        for sp in self.peers.values() {
            if sp.report_bucket_start.is_nil() {
                continue;
            }
            let age = now - sp.report_bucket_start;
            if age >= REPORT_BUCKET * 2 {
                continue;
            }
            let mut combined: BTreeMap<PeerKey, SubjectTally> = sp.reports_about.clone();
            if age < REPORT_BUCKET {
                for (&subject, tally) in &sp.prev_reports_about {
                    let e = combined.entry(subject).or_default();
                    e.hits = e.hits.saturating_add(tally.hits);
                    e.late = e.late.saturating_add(tally.late);
                    e.misses = e.misses.saturating_add(tally.misses);
                }
            }
            reporters += usize::from(!combined.is_empty());
            for (subject, tally) in combined {
                let tot = tally.total();
                let share = tally.hit_share();
                let zero_del_fail =
                    tally.hits == 0 && tally.late == 0 && tally.misses >= MIN_ZERO_DELIVERY_MISSES;
                if tot >= MIN_REPORTED_SERVED && share >= SERVED_SHARE {
                    votes.entry(subject).or_insert((0, 0)).0 += 1;
                } else if zero_del_fail || (tot >= MIN_REPORTED_FAILED && share < UNSERVED_SHARE) {
                    votes.entry(subject).or_insert((0, 0)).1 += 1;
                }
            }
        }

        self.hub_votes = REPORT_QUORUM.max((reporters as f64 * HUB_SHARE).ceil() as usize);

        // 2. Inspect each peer's health, silence, dead-link eviction, and per-link cap.
        let keys: Vec<PeerKey> = self.peers.keys().copied().collect();
        let mut to_close: Vec<(PeerKey, Stream)> = Vec::new();
        for peer in keys {
            let tier = peer_tier(peer);
            let link = peer_link(peer);
            let (served, failed) = votes.get(&peer).copied().unwrap_or((0, 0));

            let Some(sp) = self.peers.get_mut(&peer) else {
                continue;
            };
            sp.served_votes = served;
            sp.failed_votes = failed;
            if let Some(l) = link {
                sp.is_dc = l.kind == crate::meter_log::MeterLinkKind::DataChannel;
                if let Some(b) = l.base_rtt {
                    sp.base_rtt = Some(sp.base_rtt.map_or(b, |prev| prev.min(b)));
                }
            }

            if sp.streams.is_empty() {
                sp.stalled_since = Time::NIL;
                sp.stale_drops_since_check = 0;
                continue;
            }

            // Track whether our own pushes to this holder kept up.
            let kept = sp.stale_drops_since_check == 0;
            sp.stale_drops_since_check = 0;
            if kept {
                sp.kept_streak = sp.kept_streak.saturating_add(1).min(KEPT_CHECKS);
            } else {
                sp.kept_streak = 0;
            }

            // Silent-holder own-observation check (after brief probation).
            let past_silent_probation =
                !sp.holder_since.is_nil() && now - sp.holder_since >= Duration::from_secs(2);
            if past_silent_probation
                && let Some((_, at)) = sp.sample_chunk
                && now - at >= ANNOUNCE_TIMEOUT
            {
                sp.sample_chunk = None;
                sp.silent_checks = sp.silent_checks.saturating_add(1);
                if sp.silent_checks >= SILENT_BAR_CHECKS {
                    sp.bar(now);
                }
            }

            // Reporter-quorum bar (only when our own pushes kept up and past 3 s tenure).
            let past_probation =
                !sp.holder_since.is_nil() && now - sp.holder_since >= Duration::from_secs(3);
            if past_probation
                && sp.kept_streak >= KEPT_CHECKS
                && served + failed >= REPORT_QUORUM
                && failed > served
            {
                sp.bar(now);
            }

            // Abrupt-death / individual-stall fast eviction: require our own
            // uplink to be clear (low shared queue and no shared congestion) AND
            // that the holder is actually silent or delivering well below its
            // assigned stream rate, so healthy high-rate holders (e.g. a relay
            // carrying a full copy over a cable uplink) are never self-evicted
            // merely because transport unsent stays above one frame during bursts.
            let assigned_bps = sp.streams.len() as f64 * stream_cost_bps;
            let live_high_rate = link.is_some_and(|l| {
                l.echo_age < DEAD_HOLDER_EVICT * 2
                    && assigned_bps > 0.0
                    && l.delivered_bps >= assigned_bps * 0.65
                    && l.delivered_bps >= 500_000.0
            });
            let dead_or_stalled = link.is_some_and(|l| {
                l.echo_age >= DEAD_HOLDER_EVICT * 2 || (l.stalled && !live_high_rate)
            });
            if dead_or_stalled && own_uplink_clear {
                if sp.stalled_since.is_nil() {
                    sp.stalled_since = now;
                }
            } else {
                sp.stalled_since = Time::NIL;
            }
            let evict_dead =
                !sp.stalled_since.is_nil() && now - sp.stalled_since >= DEAD_HOLDER_EVICT;

            if sp.is_barred(now) || tier == PeerTier::Defector || evict_dead {
                for &s in &sp.streams {
                    to_close.push((peer, s));
                }
                sp.stalled_since = Time::NIL;
                continue;
            }

            // Per-holder bottleneck spilling ONLY when LoopMeter has proven this
            // individual link is stalled while other active links drain cleanly,
            // and never dropping the sole subscriber of any stream.
            if congestion == CongestionLevel::Clear
                && stream_cost_bps > 0.0
                && let Some(l) = link
            {
                let assigned_bps = sp.streams.len() as f64 * stream_cost_bps;
                if l.stalled && l.delivered_bps > 0.0 && l.delivered_bps < assigned_bps * 0.80 {
                    let sustainable = ((l.delivered_bps / stream_cost_bps).floor() as usize)
                        .clamp(1, self.stream_count);
                    if sustainable < sp.streams.len() {
                        sp.link_cap = Some(sustainable);
                        sp.link_clear_since = Time::NIL;
                        let drop_n = sp.streams.len() - sustainable;
                        let mut dropped = 0usize;
                        for &s in sp.streams.iter().rev() {
                            if dropped >= drop_n {
                                break;
                            }
                            let cov = self
                                .stream_subs
                                .get(usize::from(s))
                                .map_or(0, BTreeSet::len);
                            if cov > 1 {
                                to_close.push((peer, s));
                                dropped += 1;
                            }
                        }
                    }
                } else if !l.stalled
                    && let Some(cap) = sp.link_cap
                {
                    if sp.link_clear_since.is_nil() {
                        sp.link_clear_since = now;
                    } else if now - sp.link_clear_since >= SPILL_RECOVER {
                        let next = cap + 1;
                        sp.link_cap = (next < self.stream_count).then_some(next);
                        sp.link_clear_since = now;
                    }
                }
            }
        }

        for (peer, s) in to_close {
            self.note_stream_cancel(peer, s);
            actions.close.push((peer, s));
        }

        // 3. Enforce node slot budget (always keeping at least 1 subscriber per
        //    stream, shedding hubs last, and otherwise from the most-loaded
        //    holders first to preserve striping).
        let budget = slot_budget.max(self.stream_count);
        let hub_votes = self.hub_votes;
        while self.total_slots() > budget {
            let peers = &self.peers;
            let candidate = self
                .stream_subs
                .iter()
                .enumerate()
                .filter(|(_, subs)| subs.len() > 1)
                .flat_map(|(s_idx, subs)| {
                    subs.iter().copied().filter_map(move |p| {
                        let sp = peers.get(&p)?;
                        Some((
                            subs.len(),
                            !sp.is_hub(hub_votes),
                            sp.streams.len(),
                            sp.rank_key(),
                            p,
                            s_idx as Stream,
                        ))
                    })
                })
                .max_by_key(|&(cov, not_hub, load, rk, _, _)| (cov, not_hub, load, rk));
            let Some((_, _, _, _, peer, stream)) = candidate else {
                break;
            };
            self.note_stream_cancel(peer, stream);
            actions.close.push((peer, stream));
        }

        // 4. Ask non-holder neighbours for ANNOUNCE reports when neighbours > full copies.
        let full_copies = budget / self.stream_count;
        if self.peers.len() > full_copies {
            for (&peer, sp) in &mut self.peers {
                if !peer_has_handshake(peer) {
                    continue;
                }
                if sp.last_report_ask.is_nil() || now - sp.last_report_ask >= REPORT_ASK_INTERVAL {
                    sp.last_report_ask = now;
                    actions.ask_reports.push(peer);
                }
            }
        }

        actions
    }
}
