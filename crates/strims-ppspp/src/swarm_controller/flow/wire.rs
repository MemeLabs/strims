// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Peer reputation, wire helpers, HAVE batching, and QoS weights for `flow`.

use strims_base::time::{Duration, Time};
use strims_binmap::{Bin, Map};

use crate::store::Buffer;
use crate::{DeliveryMode, MAX_PEER_QOS_WEIGHT, MIN_PEER_QOS_WEIGHT};

/// Grace period for a newly joined peer after we first send it data before
/// silence classifies it as a defector.
pub const NEWCOMER_GRACE: Duration = Duration::from_secs(2);
/// Longer bootstrap grace before we have sent a peer any data yet, so honest
/// newcomers joining a busy large swarm are not refused while awaiting their
/// first chunks.
const JOIN_BOOTSTRAP_GRACE: Duration = Duration::from_secs(6);
/// Silence horizon for recent valid data before falling back to participant/defector.
pub const SILENT_HORIZON: Duration = Duration::from_secs(4);
/// Longer silence horizon for peers that have previously announced chunks, so a
/// temporarily stalled honest viewer during a capacity drop is not misclassified
/// as a defector while never-announcing free riders are still caught at `NEWCOMER_GRACE`.
const PARTICIPANT_SILENT_HORIZON: Duration = Duration::from_secs(12);
/// Prompt HAVE hold before sending a lone HAVE frame.
pub const PROMPT_HAVE_HOLD: Duration = Duration::from_millis(15);
/// Coalescing hold for echoed HAVEs back to an open parent or data sender
/// (coalesces a munro burst while keeping parent ACKs and link echoes fresh).
pub const ECHO_HAVE_HOLD: Duration = Duration::from_millis(100);
/// Lazy HAVE hold before sending a lone HAVE frame.
pub const LAZY_HAVE_HOLD: Duration = Duration::from_millis(300);
/// Coalescing hold for a seed's fresh-chunk HAVEs to its active holders so a
/// whole munro coalesces into a single power-of-2 bin.
pub const SEED_HOLDER_HAVE_HOLD: Duration = Duration::from_millis(5);
/// Extra HAVE coalescing hold on DataChannel stacks when congested.
pub const DC_CONGESTED_HAVE_HOLD: Duration = Duration::from_millis(250);
/// Window after channel open during which HAVEs go promptly.
pub const EAGER_AFTER_OPEN: Duration = Duration::from_secs(1);
/// Window after a peer sends a REQUEST during which HAVEs go promptly.
pub const EAGER_AFTER_REQUEST: Duration = Duration::from_secs(1);
/// Initial retry interval for RESTART while peer HANDSHAKE is pending.
pub const INITIAL_RESTART_INTERVAL: Duration = Duration::from_millis(50);
/// Steady interval between RESTART messages while peer HANDSHAKE is pending.
pub const RESTART_INTERVAL: Duration = Duration::SECOND;

/// Local observation-based peer reciprocity tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PeerTier {
    /// Sends verified new data to us (highest priority).
    Contributor,
    /// Announces fresh chunks and is not a proven liar/withholder.
    Participant,
    /// Newly joined within [`NEWCOMER_GRACE`].
    Newcomer,
    /// Silent past grace or proven liar/withholder (zero push slots, throttled
    /// residual answers).
    Defector,
}

/// Per-peer reputation state tracked strictly from local verified observations.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PeerReputation {
    pub(crate) joined_at: Time,
    pub(crate) first_sent_data_at: Time,
    pub(crate) last_have_at: Time,
    pub(crate) last_valid_data_at: Time,
    pub(crate) verified_chunks: u64,
    pub(crate) verified_push_chunks: u64,
    pub(crate) invalid_chunks: u64,
    /// Consecutive zero-delivery push prunes or unanswered pull probes.
    pub(crate) liar_strikes: u32,
    pub(crate) liar_until: Time,
}

impl PeerReputation {
    pub(crate) fn new(now: Time) -> PeerReputation {
        PeerReputation {
            joined_at: now,
            first_sent_data_at: Time::NIL,
            last_have_at: Time::NIL,
            last_valid_data_at: Time::NIL,
            verified_chunks: 0,
            verified_push_chunks: 0,
            invalid_chunks: 0,
            liar_strikes: 0,
            liar_until: Time::NIL,
        }
    }

    pub(crate) fn note_sent_data(&mut self, now: Time) {
        if self.first_sent_data_at.is_nil() {
            self.first_sent_data_at = now;
        }
    }

    pub(crate) fn note_have(&mut self, now: Time) {
        self.last_have_at = now;
    }

    pub(crate) fn note_valid_data(&mut self, now: Time, new: bool, pushed: bool) {
        self.last_valid_data_at = now;
        if new {
            self.verified_chunks = self.verified_chunks.saturating_add(1);
        }
        if pushed {
            self.verified_push_chunks = self.verified_push_chunks.saturating_add(1);
        }
        if new || pushed {
            self.liar_strikes = 0;
            self.liar_until = Time::NIL;
        }
    }

    pub(crate) fn note_invalid_data(&mut self, now: Time) {
        self.invalid_chunks = self.invalid_chunks.saturating_add(1);
        self.add_liar_strike(now);
    }

    /// Records a strike from an unanswered pull probe or zero-delivery push
    /// prune only when the peer has never delivered valid data to us and is not
    /// already inside an active strike window (preventing simultaneous
    /// multi-stream prunes from escalating straight to a 60 s ban).
    pub(crate) fn add_timeout_liar_strike(&mut self, now: Time) {
        if self.verified_chunks > 0 {
            return;
        }
        if !self.liar_until.is_nil() && now < self.liar_until {
            return;
        }
        self.add_liar_strike(now);
    }

    pub(crate) fn add_liar_strike(&mut self, now: Time) {
        self.liar_strikes = self.liar_strikes.saturating_add(1).min(5);
        let secs = 12i64.saturating_mul(1i64 << (self.liar_strikes - 1));
        self.liar_until = now + Duration::from_secs(secs.min(60));
    }

    /// Classifies the peer solely from local observations and `useful_rate`.
    pub(crate) fn tier(&self, now: Time, useful_rate: u64) -> PeerTier {
        if !self.liar_until.is_nil() && now < self.liar_until {
            return PeerTier::Defector;
        }
        let recent_data = !self.last_valid_data_at.is_nil()
            && now - self.last_valid_data_at <= SILENT_HORIZON * 2;
        if useful_rate > 0 || recent_data {
            return PeerTier::Contributor;
        }
        let recent_have =
            !self.last_have_at.is_nil() && now - self.last_have_at <= PARTICIPANT_SILENT_HORIZON;
        if recent_have {
            return PeerTier::Participant;
        }
        if self.joined_at.is_nil() {
            return PeerTier::Newcomer;
        }
        if !self.first_sent_data_at.is_nil() {
            if now - self.first_sent_data_at < NEWCOMER_GRACE {
                return PeerTier::Newcomer;
            }
        } else if now - self.joined_at < JOIN_BOOTSTRAP_GRACE {
            return PeerTier::Newcomer;
        }
        PeerTier::Defector
    }
}

/// First chunk of a window of `window` chunks ending at `newest`.
pub(crate) fn window_floor(newest: Bin, window: u64) -> Bin {
    Bin(newest
        .0
        .saturating_sub(window.saturating_sub(1).saturating_mul(2)))
}

/// Sets in `map` the parts of `b` that hold no data-less chunk.
pub(crate) fn set_data_parts(map: &mut Map, store: &Buffer, b: Bin) {
    if !store.has_dataless(b) {
        map.set(b);
    } else if !b.is_base() {
        set_data_parts(map, store, b.left());
        set_data_parts(map, store, b.right());
    }
}

/// Queues HAVEs of every chunk with data in the store's window into `dst`.
pub(crate) fn announce_window(held: &Map, dst: &mut Map, store: &Buffer) {
    let start = store.window_start();
    for b in held.iterate_filled() {
        if b.base_right() >= start {
            set_data_parts(dst, store, b);
        }
    }
    dst.reset_before(start);
}

/// First read position for a newly initialized receiver store.
pub(crate) fn first_position(mode: DeliveryMode, newest: Bin, window: u64) -> Bin {
    match mode {
        DeliveryMode::LOW_LATENCY => newest,
        DeliveryMode::BEST_EFFORT => window_floor(newest, (window / 2).max(1)),
        DeliveryMode::MANDATORY => Bin(0),
        _ => newest,
    }
}

/// Computes the upload QoS weight for a peer.
///
/// - At a seed: proportional to streams pushed to the peer (high for active
///   holders, minimum for non-holders).
/// - At a relay: favors active parents, push subscribers, and high-`useful_rate`
///   contributors; defectors receive `MIN_PEER_QOS_WEIGHT`.
pub(crate) fn compute_qos_weight(
    seeds_any: bool,
    pushed_streams: usize,
    total_streams: usize,
    parent_streams: usize,
    useful_rate: u64,
    max_useful_rate: u64,
    tier: PeerTier,
) -> u64 {
    if tier == PeerTier::Defector {
        return MIN_PEER_QOS_WEIGHT;
    }
    if seeds_any {
        if pushed_streams == 0 {
            return MIN_PEER_QOS_WEIGHT;
        }
        let denom = total_streams.max(1) as u64;
        let share = (pushed_streams as u64).saturating_mul(MAX_PEER_QOS_WEIGHT) / denom;
        return share.clamp(250, MAX_PEER_QOS_WEIGHT);
    }
    if max_useful_rate == 0 {
        return match tier {
            PeerTier::Contributor => MAX_PEER_QOS_WEIGHT,
            PeerTier::Newcomer => 250,
            PeerTier::Participant => {
                if pushed_streams > 0 {
                    600
                } else if parent_streams > 0 {
                    300
                } else {
                    MIN_PEER_QOS_WEIGHT
                }
            }
            PeerTier::Defector => MIN_PEER_QOS_WEIGHT,
        };
    }
    let mut w = (u128::from(useful_rate) * u128::from(MAX_PEER_QOS_WEIGHT)
        / u128::from(max_useful_rate)) as u64;
    if pushed_streams > 0 {
        // Downstream push children receive data from us rather than sending
        // useful data back; keep their forwarding weight high so relay trees
        // are not starved behind upstream/sibling traffic.
        w = w.max(600);
    } else if parent_streams > 0 {
        w = w.max(300);
    } else if tier == PeerTier::Newcomer {
        w = w.max(250);
    }
    w.clamp(MIN_PEER_QOS_WEIGHT, MAX_PEER_QOS_WEIGHT)
}
