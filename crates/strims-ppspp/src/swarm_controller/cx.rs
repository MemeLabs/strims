// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The context of a controller's calls ([`Cx`]), the frame it fills
//! ([`Frame`], [`ControlWriter`]) and the node's measured upload ([`Uplink`]).

use strims_base::path::PathReading;
use strims_base::rng::DetRng;
use strims_base::time::{Duration, Time};
use strims_binmap::{Bin, Map};

use super::legacy::LegacyKey;
use super::{DataClass, DataError, DataWritten, Payload, StoreEvent};
use crate::channel::MeteredWriter;
use crate::codec::{self, Message, MessageWriter};
use crate::loop_meter::{CongestionLevel, LoopReading, PeerLinkInfo};
use crate::meter_log::MeterInput;
use crate::meter_obs::Class;
use crate::push_read::PushReadReport;
use crate::runner::{Core, PeerKey, SwarmKey, unit_number};
use crate::store::RewindError;
use crate::swarm::Swarm;
use crate::tap::TapEvent;
use crate::upload_meter::{UploadInfo, UploadMeter};

/// What the runner gives a controller's call; valid for the call alone.
pub struct Cx<'a> {
    now: Time,
    core: &'a mut Core,
}

impl<'a> Cx<'a> {
    pub(crate) fn new(core: &'a mut Core, now: Time) -> Cx<'a> {
        Cx { now, core }
    }

    /// The time of the call: the driver's wall clock, which may step back.
    pub fn now(&self) -> Time {
        self.now
    }

    /// The node's one rng: draw from it only at points the inputs fix.
    pub fn rng(&mut self) -> &mut DetRng {
        &mut self.core.rng
    }

    // --- swarms -----------------------------------------------------------

    /// The swarm, to read; `None` for a swarm the runner doesn't have.
    pub fn swarm(&self, swarm: SwarmKey) -> Option<&Swarm> {
        self.core.swarms.get(swarm).map(|rs| &rs.swarm)
    }

    /// The swarms, in key order.
    pub fn swarms(&self) -> impl Iterator<Item = SwarmKey> + '_ {
        self.core.swarms.keys()
    }

    /// The peers with a channel in `swarm`, in the order their channels
    /// opened; none for a swarm the runner doesn't have.
    pub fn swarm_peers(&self, swarm: SwarmKey) -> impl Iterator<Item = PeerKey> + '_ {
        self.core
            .swarms
            .get(swarm)
            .into_iter()
            .flat_map(|rs| rs.channels.keys().copied())
    }

    // --- peers ------------------------------------------------------------

    /// The peers, in key order.
    pub fn peers(&self) -> impl Iterator<Item = PeerKey> + '_ {
        self.core.peers.keys()
    }

    /// Whether `peer` runs a channel in `swarm`.
    pub fn has_channel(&self, peer: PeerKey, swarm: SwarmKey) -> bool {
        self.core
            .swarms
            .get(swarm)
            .is_some_and(|rs| rs.channels.contains_key(&peer))
    }

    /// The id the driver gave `peer`, the same at every node.
    pub fn peer_id(&self, peer: PeerKey) -> Option<&[u8]> {
        self.core.peers.get(peer).map(|p| p.id.as_slice())
    }

    /// The swarms `peer` runs a channel in, in the order of the channel ids
    /// the driver gave them ([`Runner::run_swarm`](crate::Runner::run_swarm)).
    pub fn peer_swarms(&self, peer: PeerKey) -> impl Iterator<Item = SwarmKey> + '_ {
        self.core
            .peers
            .get(peer)
            .into_iter()
            .flat_map(|p| p.channels.values().copied())
    }

    /// The driver's measure of the link to `peer` as of its latest probe
    /// echo; `None` before one.
    pub fn path(&self, peer: PeerKey) -> Option<PathReading> {
        self.core.peers.get(peer).and_then(|p| p.link_path)
    }

    /// The readings of the peers' links that have one, in peer key order.
    pub fn paths(&self) -> impl Iterator<Item = PathReading> + '_ {
        self.core.peers.values().filter_map(|p| p.link_path)
    }

    /// Bytes per second, over the last minute, of verified data from `peer`
    /// that was new to the node; 0 for an unknown peer.
    pub fn useful_rate(&mut self, peer: PeerKey) -> u64 {
        let now = self.now;
        self.core
            .peers
            .get_mut(peer)
            .map_or(0, |p| p.useful.rate(now))
    }

    /// The upload weight `peer` has ([`Cx::set_weight`]), if one was set.
    pub fn weight(&self, peer: PeerKey) -> Option<u64> {
        self.core.peers.get(peer).and_then(|p| p.qos_weight)
    }

    /// Per-peer link telemetry from the coupled [`LoopMeter`](crate::loop_meter::LoopMeter),
    /// when active.
    pub fn peer_link(&self, peer: PeerKey) -> Option<PeerLinkInfo> {
        self.core.peer_links.get(&peer).copied()
    }

    /// Utilization margin scaling factor configured on the runner (1.0 by default).
    pub fn utilization_margin(&self) -> f64 {
        self.core.utilization_margin
    }

    // --- outputs ----------------------------------------------------------

    /// Asks the driver for `peer`'s frames; dropped unless
    /// [`wants_write`](super::SwarmController::wants_write) holds when the driver drains it.
    pub fn transmit(&mut self, peer: PeerKey) {
        if self.core.peers.contains_key(peer) {
            self.core.events.transmit.insert(peer);
        }
    }

    /// Sets `peer`'s share of the node's uplink.
    pub fn set_weight(&mut self, peer: PeerKey, weight: u64) {
        let weight = weight.clamp(crate::MIN_PEER_QOS_WEIGHT, crate::MAX_PEER_QOS_WEIGHT);
        if let Some(p) = self.core.peers.get_mut(peer)
            && p.qos_weight != Some(weight)
        {
            p.qos_weight = Some(weight);
            self.core.events.weights.insert(peer, weight);
        }
    }

    /// Keeps a checked PUSH_READ from a peer we push to, for the driver and
    /// the upload meter.
    pub fn push_read(&mut self, report: PushReadReport) {
        if let Some(p) = self.core.peers.get_mut(report.peer) {
            p.keep_push_read(report);
        }
    }

    /// Puts a node-wide event into the runner's tap, while the tap is on.
    pub fn tap(&mut self, event: TapEvent) {
        self.core.tap.push(event);
    }

    // --- the store --------------------------------------------------------
    //
    // Readers and `stored` hear of these changes as the call returns.

    /// Sets the swarm's read position, where local readers start, and closes
    /// the store's backlog. Bins at or past [`MAX_BIN`](crate::MAX_BIN) are ignored.
    pub fn set_offset(&mut self, swarm: SwarmKey, b: Bin) {
        if let Some(rs) = self.core.swarms.get_mut(swarm) {
            rs.swarm.set_offset(b);
            self.core.changed.insert(swarm);
        }
    }

    /// Moves the read position on, never back, to the run of stored chunks
    /// that holds chunk `b`; readers learn what they skipped.
    pub fn skip_to(&mut self, swarm: SwarmKey, b: Bin) {
        if let Some(rs) = self.core.swarms.get_mut(swarm) {
            rs.swarm.skip_to(b);
            self.core.changed.insert(swarm);
        }
    }

    /// Opens the store's backlog from chunk `from` up to the read position, or
    /// extends the open one down to `from`.
    pub fn open_backlog(&mut self, swarm: SwarmKey, from: Bin) -> Result<(), RewindError> {
        let rs = self
            .core
            .swarms
            .get_mut(swarm)
            .ok_or(RewindError::Unavailable)?;
        rs.swarm.open_backlog(from)?;
        self.core.changed.insert(swarm);
        Ok(())
    }

    /// Closes the store's backlog.
    pub fn close_backlog(&mut self, swarm: SwarmKey) {
        if let Some(rs) = self.core.swarms.get_mut(swarm) {
            rs.swarm.close_backlog();
            self.core.changed.insert(swarm);
        }
    }

    // --- the legacy controller's ------------------------------------------

    /// The runner's state, whole.
    pub(super) fn legacy_core(&mut self, _: LegacyKey) -> &mut Core {
        self.core
    }

    /// The swarm's next store event, with its readers told.
    pub(super) fn legacy_poll_store(
        &mut self,
        _: LegacyKey,
        swarm: SwarmKey,
    ) -> Option<StoreEvent> {
        self.core.poll_store(swarm)
    }

    /// The swarm, to change its store directly.
    pub(super) fn legacy_swarm_mut(&mut self, _: LegacyKey, swarm: SwarmKey) -> Option<&mut Swarm> {
        let rs = self.core.swarms.get_mut(swarm)?;
        self.core.changed.insert(swarm);
        Some(&mut rs.swarm)
    }
}

/// The node's upload as the runner's meter measures it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Uplink {
    info: UploadInfo,
}

impl Uplink {
    pub(crate) fn new(info: UploadInfo) -> Uplink {
        Uplink { info }
    }

    /// The node's upload capacity in bytes per second, at most
    /// [`Uplink::hint`]; `None` before the node sent anything and without one.
    pub fn capacity(&self) -> Option<f64> {
        self.info.capacity()
    }

    /// Data bytes the node wrote per second over the meter's window.
    pub fn rate(&self) -> u64 {
        self.info.rate
    }

    /// The upload capacity the node was configured with, bytes per second.
    pub fn hint(&self) -> Option<u64> {
        self.info.hint
    }

    /// The queueing delay below the runner, from the links' probes; `None`
    /// with too few peers.
    pub fn queue_delay(&self) -> Option<Duration> {
        self.info.queue_delay
    }

    /// The same from the links' latest round trips, which see a queue as it
    /// forms; `None` without fresh readings.
    pub fn latest_delay(&self) -> Option<Duration> {
        self.info.latest_delay
    }

    /// The links' delivery rates summed, bytes per second.
    pub fn delivered(&self) -> f64 {
        self.info.delivered
    }

    /// Closed-loop meter reading, when the coupled loop meter is active.
    pub fn loop_reading(&self) -> Option<LoopReading> {
        self.info.loop_reading
    }

    /// Shared uplink congestion level (`Clear` when the loop meter is inactive).
    pub fn congestion(&self) -> CongestionLevel {
        self.info
            .loop_reading
            .map_or(CongestionLevel::Clear, |r| r.congestion)
    }

    /// Standing low-quantile queueing excess across active non-stalled links.
    pub fn shared_queue(&self) -> Option<Duration> {
        self.info.loop_reading.and_then(|r| r.shared_queue)
    }

    /// Causally verified carried rate lower bound (bytes/s).
    pub fn verified_carried(&self) -> f64 {
        self.info
            .loop_reading
            .map_or(0.0, |r| r.verified_carried_bps)
    }

    /// Fraction of tracked peers using WebRTC data channels (`0.0..=1.0`).
    pub fn datachannel_share(&self) -> f64 {
        self.info.loop_reading.map_or(0.0, |r| r.datachannel_share)
    }

    /// Whether `UploadMeterKind::Told` is active.
    pub fn is_told(&self) -> bool {
        self.info.told
    }

    /// The meter's whole reading.
    pub(super) fn legacy_info(&self, _: LegacyKey) -> &UploadInfo {
        &self.info
    }
}

/// The writer of one channel payload of control messages; it refuses DATA,
/// INTEGRITY and SIGNED_INTEGRITY ([`codec::Error::Refused`]).
#[derive(Debug)]
pub struct ControlWriter<'b> {
    w: MeteredWriter<'b>,
}

impl<'b> ControlWriter<'b> {
    /// The room left for messages, in bytes.
    pub fn available(&self) -> usize {
        self.w.available()
    }

    /// Discards what was written into the payload.
    pub fn reset(&mut self) {
        self.w.reset();
    }

    /// The writer under it.
    pub(super) fn legacy_writer(&mut self, _: LegacyKey) -> &mut MeteredWriter<'b> {
        &mut self.w
    }
}

impl MessageWriter for ControlWriter<'_> {
    /// Writes `m` with its type byte and returns the bytes it took; DATA,
    /// INTEGRITY and SIGNED_INTEGRITY are [`codec::Error::Refused`].
    fn write(&mut self, m: &Message<'_>) -> Result<usize, codec::Error> {
        self.w.write(m)
    }
}

/// One frame for a peer: channel payloads in the order written, sent whole
/// once the call returns.
pub struct Frame<'c, 'a> {
    cx: &'c mut Cx<'a>,
    meter: &'c mut UploadMeter,
    buf: &'c mut [u8],
    peer: PeerKey,
    /// Bytes written.
    off: usize,
    /// The frame header's bytes, which go to its first data.
    header: u64,
    /// The control payloads' bytes.
    control: u64,
}

impl<'c, 'a> Frame<'c, 'a> {
    pub(crate) fn new(
        cx: &'c mut Cx<'a>,
        meter: &'c mut UploadMeter,
        buf: &'c mut [u8],
        peer: PeerKey,
        header: u64,
    ) -> Frame<'c, 'a> {
        Frame {
            cx,
            meter,
            buf,
            peer,
            off: 0,
            header,
            control: 0,
        }
    }

    /// What the frame used: its bytes, its control payloads' bytes, and the
    /// frame header's bytes left to no data.
    pub(crate) fn finish(&self) -> (usize, u64, u64) {
        (self.off, self.control, self.header)
    }

    /// The peer the frame goes to.
    pub fn peer(&self) -> PeerKey {
        self.peer
    }

    /// The call's context.
    pub fn cx(&self) -> &Cx<'a> {
        self.cx
    }

    /// The call's context, for its outputs.
    pub fn cx_mut(&mut self) -> &mut Cx<'a> {
        self.cx
    }

    /// The time of the call.
    pub fn now(&self) -> Time {
        self.cx.now
    }

    /// Nothing is written yet.
    pub fn is_empty(&self) -> bool {
        self.off == 0
    }

    /// The bytes written.
    pub fn len(&self) -> usize {
        self.off
    }

    /// The room for a channel payload's messages on `swarm`'s channel to the
    /// peer, its channel header left out; 0 without the channel.
    pub fn room(&mut self, swarm: SwarmKey) -> usize {
        let peer = self.peer;
        let Some(ch) = self
            .cx
            .core
            .swarms
            .get(swarm)
            .and_then(|rs| rs.channels.get(&peer))
        else {
            return 0;
        };
        let rest = self.buf.get_mut(self.off..).unwrap_or_default();
        MeteredWriter::new(rest, ch.peer_channel).available()
    }

    /// Writes one channel payload of control messages, as `f` writes them, on
    /// `swarm`'s channel to the peer; nothing without the channel.
    pub fn payload(
        &mut self,
        swarm: SwarmKey,
        f: impl FnOnce(&Swarm, &mut ControlWriter<'_>) -> Result<(), codec::Error>,
    ) -> Payload {
        let peer = self.peer;
        let Some(rs) = self.cx.core.swarms.get_mut(swarm) else {
            return Payload::default();
        };
        let Some(ch) = rs.channels.get_mut(&peer) else {
            return Payload::default();
        };
        let rest = self.buf.get_mut(self.off..).unwrap_or_default();
        let mut cw = ControlWriter {
            w: MeteredWriter::control(rest, ch.peer_channel),
        };
        let r = f(&rs.swarm, &mut cw);
        let (n, _) = cw.w.finish(&mut ch.metrics_out);
        self.off += n;
        self.control += n as u64;
        if n > 0 && self.meter.takes_all() {
            let of = MeterInput::Control {
                peer,
                swarm,
                bytes: n as u64,
            };
            self.meter.feed(self.cx.now, of);
        }
        Payload {
            bytes: n,
            full: r == Err(codec::Error::NotEnoughSpace),
        }
    }

    /// Writes `bin` of `swarm` as one payload: the integrity messages a peer
    /// holding `known` lacks, then the DATA. An error writes nothing.
    pub fn data(
        &mut self,
        swarm: SwarmKey,
        bin: Bin,
        known: &Map,
        class: DataClass,
    ) -> Result<DataWritten, DataError> {
        let (peer, now) = (self.peer, self.cx.now);
        let Some(rs) = self.cx.core.swarms.get_mut(swarm) else {
            return Err(DataError::Unwritable);
        };
        let Some(ch) = rs.channels.get_mut(&peer) else {
            return Err(DataError::Unwritable);
        };
        let rest = self.buf.get_mut(self.off..).unwrap_or_default();
        let mut cw = MeteredWriter::new(rest, ch.peer_channel);
        let before = cw.available();
        match rs.swarm.write_integrity(bin, known, &mut cw) {
            Ok(_) => {}
            Err(e) if e.is_not_enough_space() => return Err(DataError::Full),
            Err(_) => return Err(DataError::Unwritable),
        }
        match rs.swarm.write_data(bin, now, &mut cw) {
            Ok(_) => {}
            Err(crate::store::Error::Codec(codec::Error::NotEnoughSpace)) => {
                return Err(DataError::Full);
            }
            Err(_) => return Err(DataError::Unwritable),
        }
        let messages = before.saturating_sub(cw.available());
        let unit = (class == DataClass::Push).then(|| unit_number(rs.swarm.options(), bin));
        let (n, data) = cw.finish(&mut ch.metrics_out);
        ch.write.add(data, now);
        if let Some(p) = self.cx.core.peers.get_mut(peer) {
            p.write.add(data, now);
        }
        let bytes = self.header.saturating_add(n as u64);
        rs.upload = rs.upload.saturating_add(bytes);
        let taken = MeterInput::Taken {
            peer,
            class: match class {
                DataClass::Push => Class::Push,
                DataClass::Answer => Class::Answer,
            },
            bytes,
            swarm: Some(swarm),
            unit,
        };
        self.meter.feed(now, taken);
        self.header = 0;
        self.off += n;
        Ok(DataWritten {
            bytes,
            payload: n,
            messages,
        })
    }
}
