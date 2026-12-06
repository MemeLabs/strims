// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What the runner gives a controller's calls ([`Cx`]), the frame a
//! controller fills ([`Frame`]) and the node's upload as the runner
//! measures it ([`Uplink`]). Their fields are this module's alone. The
//! legacy controller reaches the runner's state past them through the
//! `legacy_` methods, which no other controller calls: the parent module's
//! tests fail on a call of one outside the legacy controller's sources.

use strims_base::path::PathReading;
use strims_base::rng::DetRng;
use strims_base::time::{Duration, Time};
use strims_binmap::{Bin, Map};

use super::{DataClass, DataError, DataWritten, Payload, StoreEvent};
use crate::channel::MeteredWriter;
use crate::codec;
use crate::meter_log::MeterInput;
use crate::meter_obs::Class;
use crate::push_read::PushReadReport;
use crate::runner::{Core, PeerKey, SwarmKey, unit_number};
use crate::store::RewindError;
use crate::swarm::Swarm;
use crate::tap::TapEvent;
use crate::upload_meter::{UploadInfo, UploadMeter};

/// What the runner gives a controller's call: the time, the node's rng,
/// read views of the swarms and peers, the outputs, and the operations a
/// controller may make on a swarm's store.
pub struct Cx<'a> {
    now: Time,
    core: &'a mut Core,
}

impl<'a> Cx<'a> {
    pub(crate) fn new(core: &'a mut Core, now: Time) -> Cx<'a> {
        Cx { now, core }
    }

    /// The time of the call.
    pub fn now(&self) -> Time {
        self.now
    }

    /// The node's one rng: fork children from it at points the inputs fix.
    pub fn rng(&mut self) -> &mut DetRng {
        &mut self.core.rng
    }

    // --- swarms -----------------------------------------------------------

    /// The swarm: its options, store, verifier and epoch.
    pub fn swarm(&self, swarm: SwarmKey) -> Option<&Swarm> {
        self.core.swarms.get(swarm).map(|rs| &rs.swarm)
    }

    /// The swarms, in key order.
    pub fn swarms(&self) -> impl Iterator<Item = SwarmKey> + '_ {
        self.core.swarms.keys()
    }

    /// The peers with a channel in `swarm`, in the order their channels
    /// opened.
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

    /// The id the driver gave `peer`
    /// ([`Runner::add_peer`](crate::Runner::add_peer)): it names the same
    /// peer at every node.
    pub fn peer_id(&self, peer: PeerKey) -> Option<&[u8]> {
        self.core.peers.get(peer).map(|p| p.id.as_slice())
    }

    /// The swarms `peer` runs a channel in, in the order of our channel ids.
    pub fn peer_swarms(&self, peer: PeerKey) -> impl Iterator<Item = SwarmKey> + '_ {
        self.core
            .peers
            .get(peer)
            .into_iter()
            .flat_map(|p| p.channels.values().copied())
    }

    /// The driver's measure of the link to `peer` as of its latest probe
    /// echo ([`PathReading`]), `None` before one.
    pub fn path(&self, peer: PeerKey) -> Option<PathReading> {
        self.core.peers.get(peer).and_then(|p| p.link_path)
    }

    /// The links' readings, in peer key order, of the peers that have one.
    pub fn paths(&self) -> impl Iterator<Item = PathReading> + '_ {
        self.core.peers.values().filter_map(|p| p.link_path)
    }

    /// Bytes per second, over the last minute, of the data `peer` sent that
    /// verified and was new to the node: what it gave, which junk and
    /// duplicates don't raise. 0 for an unknown peer.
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

    // --- outputs ----------------------------------------------------------

    /// Starts a write cycle of `peer`: the driver asks for frames while
    /// [`SwarmController::wants_write`](super::SwarmController::wants_write)
    /// holds ([`Event::Transmit`]).
    ///
    /// [`Event::Transmit`]: crate::Event::Transmit
    pub fn transmit(&mut self, peer: PeerKey) {
        if self.core.peers.contains_key(peer) {
            self.core.events.transmit.insert(peer);
        }
    }

    /// Sets `peer`'s share of the node's uplink, clamped to
    /// [`MIN_PEER_QOS_WEIGHT`](crate::MIN_PEER_QOS_WEIGHT)..=[`MAX_PEER_QOS_WEIGHT`](crate::MAX_PEER_QOS_WEIGHT):
    /// the driver's writer for the peer takes it at its next
    /// [`Event::QosWeight`](crate::Event::QosWeight), which goes out when the
    /// weight changes.
    pub fn set_weight(&mut self, peer: PeerKey, weight: u64) {
        let weight = weight.clamp(crate::MIN_PEER_QOS_WEIGHT, crate::MAX_PEER_QOS_WEIGHT);
        if let Some(p) = self.core.peers.get_mut(peer)
            && p.qos_weight != Some(weight)
        {
            p.qos_weight = Some(weight);
            self.core.events.weights.insert(peer, weight);
        }
    }

    /// Keeps a report a peer we push to sent of how it read our pushes, for
    /// the driver ([`Runner::take_push_reads`]) and the upload meter.
    ///
    /// [`Runner::take_push_reads`]: crate::Runner::take_push_reads
    pub fn push_read(&mut self, report: PushReadReport) {
        if let Some(p) = self.core.peers.get_mut(report.peer) {
            p.keep_push_read(report);
        }
    }

    /// Puts a node-wide event into the runner's tap, in order with its own
    /// (peers and channels coming and going), while the tap is on.
    pub fn tap(&mut self, event: TapEvent) {
        self.core.tap.push(event);
    }

    // --- the store --------------------------------------------------------
    //
    // The swarm's local readers, and the controller's `stored`, hear of
    // what these change as the call returns.

    /// Sets the swarm's first read position: local readers read from chunk
    /// `b` on. Bins at or past [`MAX_BIN`](crate::MAX_BIN) are ignored.
    pub fn set_offset(&mut self, swarm: SwarmKey, b: Bin) {
        if let Some(rs) = self.core.swarms.get_mut(swarm) {
            rs.swarm.set_offset(b);
            self.core.changed.insert(swarm);
        }
    }

    /// Moves the read position on to chunk `b`, past chunks readers wait
    /// on: they learn what they skipped.
    pub fn skip_to(&mut self, swarm: SwarmKey, b: Bin) {
        if let Some(rs) = self.core.swarms.get_mut(swarm) {
            rs.swarm.skip_to(b);
            self.core.changed.insert(swarm);
        }
    }

    /// Opens the store's backlog from `from` on, or extends it down to
    /// `from`: chunks the store takes there are for local readers alone.
    /// Refused where it doesn't fit the store's ring or the verifier's.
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

    /// Closes the store's backlog: its chunks count as before the window
    /// again.
    pub fn close_backlog(&mut self, swarm: SwarmKey) {
        if let Some(rs) = self.core.swarms.get_mut(swarm) {
            rs.swarm.close_backlog();
            self.core.changed.insert(swarm);
        }
    }

    // --- the legacy controller's ------------------------------------------

    /// The runner's state, whole.
    pub(super) fn legacy_core(&mut self) -> &mut Core {
        self.core
    }

    /// The swarm's store events to hand the controller now, with its
    /// readers told: for a controller that changes a store directly
    /// ([`Cx::legacy_swarm_mut`]), at the point it must hear of them.
    pub(super) fn legacy_poll_store(&mut self, swarm: SwarmKey) -> Option<StoreEvent> {
        self.core.poll_store(swarm)
    }

    /// The swarm, to change its store directly: the controller hears of it
    /// as the call returns, or through [`Cx::legacy_poll_store`].
    pub(super) fn legacy_swarm_mut(&mut self, swarm: SwarmKey) -> Option<&mut Swarm> {
        let rs = self.core.swarms.get_mut(swarm)?;
        self.core.changed.insert(swarm);
        Some(&mut rs.swarm)
    }
}

/// The node's upload as the runner measures it
/// ([`SwarmController::uplink`](super::SwarmController::uplink)).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Uplink {
    info: UploadInfo,
}

impl Uplink {
    pub(crate) fn new(info: UploadInfo) -> Uplink {
        Uplink { info }
    }

    /// The meter's reading of the uplink's capacity in bytes per second, at
    /// most the capacity the driver knows; `None` before it has one.
    pub fn capacity(&self) -> Option<f64> {
        self.info.capacity()
    }

    /// Data bytes the node wrote per second over the meter's window.
    pub fn rate(&self) -> u64 {
        self.info.rate
    }

    /// The capacity the driver knows, bytes per second.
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

    /// The links' delivery rates summed, bytes per second: what the uplink
    /// carries while a queue stands below the runner.
    pub fn delivered(&self) -> f64 {
        self.info.delivered
    }

    /// The meter's whole reading.
    pub(super) fn legacy_info(&self) -> &UploadInfo {
        &self.info
    }
}

/// One frame the runner fills for a peer
/// ([`SwarmController::write`](super::SwarmController::write)): channel
/// payloads of control messages ([`Frame::payload`]) and of data
/// ([`Frame::data`]), as many as fit. The runner counts each as it is
/// written, and feeds the upload meter: a payload's bytes as control, a
/// DATA's as a push or an answer.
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
    /// peer; 0 without the channel.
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

    /// Writes one channel payload of control messages on `swarm`'s channel
    /// to the peer: `f` writes them, given the swarm. What fit stays when
    /// `f` runs out of room ([`codec::Error::NotEnoughSpace`]), which ends
    /// the frame ([`Payload::full`]). The writer refuses DATA, INTEGRITY and
    /// SIGNED_INTEGRITY ([`codec::Error::Refused`]): data goes through
    /// [`Frame::data`] alone.
    pub fn payload(
        &mut self,
        swarm: SwarmKey,
        f: impl FnOnce(&Swarm, &mut MeteredWriter<'_>) -> Result<(), codec::Error>,
    ) -> Payload {
        let peer = self.peer;
        let Some(rs) = self.cx.core.swarms.get_mut(swarm) else {
            return Payload::default();
        };
        let Some(ch) = rs.channels.get_mut(&peer) else {
            return Payload::default();
        };
        let rest = self.buf.get_mut(self.off..).unwrap_or_default();
        let mut cw = MeteredWriter::control(rest, ch.peer_channel);
        let r = f(&rs.swarm, &mut cw);
        let (n, _) = cw.finish(&mut ch.metrics_out);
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

    /// Writes `bin` of `swarm` to the peer as one channel payload: the
    /// integrity messages a peer that holds `known` lacks, then the DATA.
    /// It goes whole or not at all: a [`DataError::Full`] wrote nothing.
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
