// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Link announcements on port [`LINK_ANNOUNCE_PORT`], for
//! [`Routing::Learned`](crate::Routing::Learned).
//!
//! A host tells its direct links which hosts it is linked to, and passes on
//! the lists its own links announced to it. Every host so knows the links
//! within three hops of it before any traffic has passed: a message to a
//! destination nobody has heard from travels blind for at most two hops
//! before it reaches a host that knows a path.
//!
//! - **When:** [`ANNOUNCE_DELAY`] after this host's links or a neighbour's
//!   announced list change, but under sustained change at intervals that
//!   double up to [`ANNOUNCE_MAX_WAIT`], and only if there is something to
//!   tell. A new link is told [`ANNOUNCE_DELAY`] after it came up whatever
//!   the interval. Every link is told everything again every
//!   [`ANNOUNCE_INTERVAL`], well inside the learned-link ttl.
//! - **To links that announce:** a broadcast flagged [`M_NORELAY`].
//! - **To the other links**, with [`Config::announce_reach`] 2 (the
//!   default): a broadcast without `M_NORELAY` whose trailer already holds
//!   [`MAX_MESSAGE_HOPS`] - 1 entries, all written and signed by this host.
//!   The padding keeps it to at most one hop beyond the first relay, the
//!   one link closest to this host's id, so a relay forwards at most one
//!   frame per announcement it gets. Hosts on the far side of a link that
//!   doesn't announce so learn this host's links too. Learned hosts never
//!   relay an announcement.
//! - **Body:**
//!
//!   ```text
//!   version (1) | flags (1; bit 0: the own list is complete)
//!   count (1) | count host ids          this host's routed links, in id order
//!   then, until the end, per link:      hosts that link announced
//!     host id | count (1) | count host ids
//!   ```
//!
//!   At most [`MAX_ANNOUNCED_LINKS`] own links and [`MAX_ANNOUNCED_IDS`]
//!   ids in all (8 KiB). A complete own list replaces the links learned
//!   for the sender; everything else only adds learned links. A host two
//!   hops away is named once, under one of the links that lead to it, as
//!   the receiver needs only its distance through the sender. A link that
//!   announces and has been told the rest gets the own list and the hosts
//!   not named to it yet. A host passes on only lists it received
//!   first-hand (in one hop) within the learned-link ttl, so stale links
//!   can't circulate.
//! - **Trust:** an announcement whose trailer holds only its sender came in
//!   one hop, from the vnic peer the frame came from. One relayed once
//!   names its sender in the first trailer entry, which only
//!   [`VerifyMode::Audit`](crate::VerifyMode)/`Enforce` check. A peer can
//!   claim links it doesn't have, as it can forge trailer entries.
//!
//! [`Config::announce_reach`]: crate::Config::announce_reach

use std::collections::{BTreeMap, BTreeSet};

use strims_base::time::{Duration, Time};
use strims_kademlia::{ID, ID_LENGTH};

use strims_vnic::PeerKey;

use crate::host::{Host, Inbound};
use crate::message::{M_BROADCAST, M_NORELAY, MAX_MESSAGE_HOPS, append_trailer_entry};
use crate::{Error, NetworkId};

/// The port. It must stay unassigned in the v2 protocol (services use
/// 10–12 and 14, apps reserve ports from 1000 up), so that hosts that don't
/// announce have no handler on it.
pub const LINK_ANNOUNCE_PORT: u16 = 20;
/// How often a host repeats its announcement.
pub const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(2 * 60);
/// How long a host waits after a change before announcing.
pub const ANNOUNCE_DELAY: Duration = Duration::SECOND;
/// The longest a change waits for the last announcement to age.
pub const ANNOUNCE_MAX_WAIT: Duration = Duration::from_secs(16);
/// The most own links one announcement lists.
pub const MAX_ANNOUNCED_LINKS: usize = 64;
/// The most host ids one announcement carries (8 KiB).
pub const MAX_ANNOUNCED_IDS: usize = 256;

const VERSION: u8 = 1;
const COMPLETE: u8 = 1;

/// One network's announcements: the lists this host's links announced to
/// it, what it told them, and when it tells them more.
#[derive(Debug, Default)]
pub(crate) struct Announcer {
    /// Each link's list, with when it last came. Bounded by the links, each
    /// list by [`MAX_ANNOUNCED_LINKS`].
    lists: BTreeMap<ID, (Time, Vec<ID>)>,
    /// The links that were told everything once. Bounded by the links.
    told: BTreeSet<ID>,
    /// The own list last told to every link.
    own: Vec<ID>,
    /// The hosts two hops away as last told, each with the link it was
    /// named under. Bounded by [`MAX_ANNOUNCED_IDS`].
    beyond: BTreeMap<ID, ID>,
    /// Something changed since every link was last told.
    pending: bool,
    /// When every link was last told (`Time::NIL`: never), and the least
    /// time until the next.
    spread_at: Time,
    wait: Duration,
    /// When every link is next told everything (`Time::NIL`: at once).
    refresh_at: Time,
}

impl Announcer {
    /// Stores `id`'s list; returns whether it changed.
    fn set(&mut self, now: Time, id: ID, links: &[ID]) -> bool {
        let (seen, list) = self.lists.entry(id).or_default();
        *seen = now;
        if list.as_slice() == links {
            return false;
        }
        list.clear();
        list.extend_from_slice(links);
        true
    }

    pub(crate) fn remove(&mut self, id: &ID) {
        self.lists.remove(id);
        self.told.remove(id);
    }

    /// The links `id` last announced, in id order.
    pub(crate) fn links_of(&self, id: &ID) -> &[ID] {
        self.lists.get(id).map_or(&[], |(_, l)| l)
    }

    /// Whether `id` announced its links since `since`, so routes with
    /// [`Routing::Learned`](crate::Routing::Learned).
    fn announced_since(&self, id: &ID, since: Time) -> bool {
        self.lists
            .get(id)
            .is_some_and(|(seen, _)| !seen.before(since))
    }

    /// No announcement for so long that the next change needn't wait.
    fn quiet(&self, now: Time) -> bool {
        self.spread_at.is_nil() || now - self.spread_at > ANNOUNCE_MAX_WAIT * 2
    }

    /// When every link may next be told of a change.
    fn spread_due(&self, now: Time) -> Time {
        if self.quiet(now) {
            now
        } else {
            self.spread_at + self.wait
        }
    }

    /// Notes a change; returns when to announce it to the links `routed`.
    pub(crate) fn change(&mut self, now: Time, mut routed: impl Iterator<Item = ID>) -> Time {
        self.pending = true;
        let soon = now + ANNOUNCE_DELAY;
        if routed.any(|id| !self.told.contains(&id)) {
            soon
        } else {
            soon.max(self.spread_due(now))
        }
    }

    /// Every link is told now.
    fn spread(&mut self, now: Time) {
        self.wait = if self.quiet(now) {
            ANNOUNCE_DELAY
        } else {
            (self.wait * 2).min(ANNOUNCE_MAX_WAIT)
        };
        self.spread_at = now;
    }

    /// The hosts that `own`'s lists received since `fresh` name beyond
    /// `own` and `me`, each under one link: the one it was last told under
    /// while that holds. Within the bound on ids.
    fn beyond(&self, me: &ID, own: &[ID], fresh: Time) -> BTreeMap<ID, ID> {
        let list = |via: &ID| {
            own.binary_search(via).ok()?;
            let (seen, list) = self.lists.get(via)?;
            (!seen.before(fresh)).then_some(list)
        };
        let kept = self
            .beyond
            .iter()
            .filter(|(id, via)| list(via).is_some_and(|l| l.contains(id)))
            .map(|(id, via)| (*id, *via));
        let all = own
            .iter()
            .filter_map(|via| Some((via, list(via)?)))
            .flat_map(|(via, l)| l.iter().map(move |id| (*id, *via)));
        let mut out = BTreeMap::new();
        let mut vias = BTreeSet::new();
        let budget = MAX_ANNOUNCED_IDS.saturating_sub(own.len());
        for (id, via) in kept.chain(all) {
            if id == *me || own.binary_search(&id).is_ok() || out.contains_key(&id) {
                continue;
            }
            let new = usize::from(!vias.contains(&via));
            if out.len() + vias.len() + 1 + new > budget {
                continue;
            }
            vias.insert(via);
            out.insert(id, via);
        }
        out
    }
}

/// The part of the sorted own links an announcement lists.
fn listed(own: &[ID]) -> &[ID] {
    own.get(..MAX_ANNOUNCED_LINKS).unwrap_or(own)
}

/// Encodes an announcement of the sorted links `own` and of the hosts
/// `beyond` them (host, link), without those whose link isn't listed.
fn encode(out: &mut Vec<u8>, own: &[ID], beyond: impl Iterator<Item = (ID, ID)>) {
    let complete = own.len() <= MAX_ANNOUNCED_LINKS;
    let own = listed(own);
    out.push(VERSION);
    out.push(if complete { COMPLETE } else { 0 });
    // invariant: at most MAX_ANNOUNCED_LINKS < 256.
    out.push(own.len() as u8);
    for id in own {
        out.extend_from_slice(&id.to_bytes());
    }
    let mut lists: BTreeMap<ID, Vec<ID>> = BTreeMap::new();
    for (id, via) in beyond {
        if own.binary_search(&via).is_ok() {
            lists.entry(via).or_default().push(id);
        }
    }
    for (via, list) in lists {
        out.extend_from_slice(&via.to_bytes());
        // invariant: from one announced list, at most MAX_ANNOUNCED_LINKS
        // long.
        out.push(list.len() as u8);
        for id in list {
            out.extend_from_slice(&id.to_bytes());
        }
    }
}

/// A decoded announcement.
struct Announcement<'a> {
    complete: bool,
    own: &'a [[u8; ID_LENGTH]],
    /// The rest: neighbour lists.
    rest: &'a [u8],
}

fn decode(b: &[u8]) -> Result<Announcement<'_>, Error> {
    let bad = || Error::Decode("link announcement".to_owned());
    let (&[version, flags, count], rest) = b.split_first_chunk::<3>().ok_or_else(bad)?;
    if version != VERSION {
        return Err(bad());
    }
    let n = usize::from(count) * ID_LENGTH;
    let own = rest.get(..n).ok_or_else(bad)?.as_chunks::<ID_LENGTH>().0;
    Ok(Announcement {
        complete: flags & COMPLETE != 0,
        own,
        rest: rest.get(n..).unwrap_or_default(),
    })
}

/// The next neighbour list in `rest`: (neighbour, its links, the rest).
#[allow(clippy::type_complexity)]
fn next_list(rest: &[u8]) -> Option<(ID, &[[u8; ID_LENGTH]], &[u8])> {
    let (id, rest) = rest.split_first_chunk::<ID_LENGTH>()?;
    let (&count, rest) = rest.split_first()?;
    let n = usize::from(count) * ID_LENGTH;
    let links = rest.get(..n)?.as_chunks::<ID_LENGTH>().0;
    Some((ID::from_bytes(id), links, rest.get(n..)?))
}

impl<H: Copy> Host<H> {
    /// Tells the routed links of `net` what is due, and schedules the next
    /// announcement: everything to links not told yet, and to all of them
    /// every [`ANNOUNCE_INTERVAL`]; to the rest what changed. It goes one
    /// hop to the links that announce themselves, and with a reach of 2
    /// ([`Config::announce_reach`]) to the others, which always get
    /// everything, as who hears them there may change.
    ///
    /// [`Config::announce_reach`]: crate::Config::announce_reach
    pub(crate) fn link_announce(&mut self, now: Time, net: NetworkId) -> Result<(), Error> {
        let n = self.networks.get_mut(net).ok_or(Error::NetworkNotFound)?;
        let a = &mut n.announcer;
        let mut own: Vec<ID> = n.routes.iter().map(|r| r.id).collect();
        if own.is_empty() {
            *a = Announcer::default();
            n.announce_at = Time::NIL;
            return Ok(());
        }
        own.sort();
        let fresh = now - self.config.topology_ttl;
        let refresh = a.refresh_at.is_nil() || !now.before(a.refresh_at);
        let mut news = None;
        if refresh || (a.pending && !now.before(a.spread_due(now))) {
            a.pending = false;
            let beyond = a.beyond(&self.id, listed(&own), fresh);
            let new: Vec<(ID, ID)> = beyond
                .iter()
                .filter(|(id, via)| a.beyond.get(id) != Some(via))
                .map(|(id, via)| (*id, *via))
                .collect();
            a.beyond = beyond;
            if refresh || !new.is_empty() || a.own != own {
                a.spread(now);
                a.own.clone_from(&own);
                news = Some(new);
            }
        }
        if refresh {
            a.refresh_at = now + ANNOUNCE_INTERVAL;
        }
        n.announce_at = if a.pending {
            a.refresh_at.min(a.spread_due(now))
        } else {
            a.refresh_at
        };

        let reach = self.config.announce_reach.clamp(1, 2);
        let (mut near, mut far, mut rest) = (Vec::new(), Vec::new(), Vec::new());
        for r in n.routes.iter() {
            let first = a.told.insert(r.id);
            if !first && news.is_none() {
                continue;
            }
            let announces = a.announced_since(&r.id, fresh);
            if announces && !first && !refresh {
                rest.push(r.peer);
            } else if announces || reach == 1 {
                near.push(r.peer);
            } else {
                far.push(r.peer);
            }
        }
        let mut full = self.pool.take();
        encode(
            &mut full,
            &own,
            a.beyond.iter().map(|(id, via)| (*id, *via)),
        );
        let mut change = self.pool.take();
        encode(&mut change, &own, news.into_iter().flatten());
        let mut res = Ok(());
        for (reach, body, peers) in [(1, &full, &near), (reach, &full, &far), (1, &change, &rest)] {
            if peers.is_empty() {
                continue;
            }
            match self.send_announcement(now, net, body, reach, peers) {
                Ok(()) => self.metrics.link_announcements_sent += 1,
                Err(e) => res = Err(e),
            }
        }
        self.pool.put(full);
        self.pool.put(change);
        res
    }

    /// Queues an announcement on `peers`. With a reach of 1 it is flagged
    /// [`M_NORELAY`]. With a reach of 2 it isn't, and this host writes
    /// [`MAX_MESSAGE_HOPS`] - 1 trailer entries: arriving with four, it
    /// may be relayed to `MAX_MESSAGE_REPLICAS - 4 = 1` link, where the
    /// trailer is full.
    fn send_announcement(
        &mut self,
        now: Time,
        net: NetworkId,
        body: &[u8],
        reach: usize,
        peers: &[PeerKey],
    ) -> Result<(), Error> {
        let (flags, entries) = match reach {
            1 => (M_BROADCAST | M_NORELAY, 1),
            _ => (M_BROADCAST, MAX_MESSAGE_HOPS + 1 - reach),
        };
        let id = self.id;
        let header = self.new_header(
            net,
            id,
            LINK_ANNOUNCE_PORT,
            LINK_ANNOUNCE_PORT,
            body.len(),
            flags,
            entries,
        )?;
        let mut wire = self.encode_new(now, &header, body)?;
        for _ in 1..entries {
            append_trailer_entry(&mut wire, now, &id, &self.signer);
        }
        self.enqueue(now, net, wire, peers);
        Ok(())
    }

    /// Port [`LINK_ANNOUNCE_PORT`]: learn a neighbour's links and the
    /// links of its neighbours.
    pub(crate) fn link_announce_handle(
        &mut self,
        now: Time,
        net: NetworkId,
        msg: &Inbound<'_>,
    ) -> Result<(), Error> {
        // Hops past the sender's own trailer entries: 1 from the
        // neighbour itself (every entry is the frame's sender), 2 through
        // one relay.
        let distance = msg.hops.saturating_sub(msg.lead) + 1;
        if msg.lead == 0 || distance > 2 {
            return Ok(());
        }
        let a = decode(msg.body)?;
        let mut own = [ID::MIN; MAX_ANNOUNCED_LINKS];
        let mut len = 0;
        for (slot, id) in own.iter_mut().zip(a.own) {
            *slot = ID::from_bytes(id);
            len += 1;
        }
        let own = own.get(..len).unwrap_or_default();
        let n = self.networks.get_mut(net).ok_or(Error::NetworkNotFound)?;
        n.topology.set_links(now, msg.src, own, a.complete);
        // A changed list goes into this host's next announcement; only
        // first-hand lists are passed on.
        if distance == 1 && n.by_host.contains_key(&msg.src) && n.announcer.set(now, msg.src, own) {
            n.links_changed = true;
        }
        let mut rest = a.rest;
        let mut ids = 0;
        while let Some((id, links, r)) = next_list(rest) {
            rest = r;
            ids += 1 + links.len();
            if ids > MAX_ANNOUNCED_IDS {
                break;
            }
            // Only lists of the sender's own links.
            if !own.contains(&id) {
                continue;
            }
            for m in links {
                n.topology.learn_edge(now, id, ID::from_bytes(m));
            }
        }
        self.metrics.link_announcements_received += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    fn id(i: u64) -> ID {
        ID([i, 0, 0, 0])
    }

    fn t(s: i64) -> Time {
        Time::from_unix(1000, 0) + Duration::from_secs(s)
    }

    /// The (link, hosts) lists of an announcement.
    fn lists(rest: &[u8]) -> Vec<(ID, Vec<ID>)> {
        let mut out = Vec::new();
        let mut rest = rest;
        while let Some((id, links, r)) = next_list(rest) {
            out.push((id, links.iter().map(ID::from_bytes).collect()));
            rest = r;
        }
        assert!(rest.is_empty());
        out
    }

    #[test]
    fn codec() {
        let own = [id(1), id(2)];
        let mut b = Vec::new();
        // Only hosts under listed links are encoded.
        let beyond = [(id(5), id(1)), (id(6), id(1)), (id(7), id(9))];
        encode(&mut b, &own, beyond.into_iter());
        let a = decode(&b).unwrap();
        assert!(a.complete);
        let got: Vec<ID> = a.own.iter().map(ID::from_bytes).collect();
        assert_eq!(got, own);
        assert_eq!(lists(a.rest), [(id(1), vec![id(5), id(6)])]);
        // Truncated, wrong version, empty.
        assert!(decode(&b[..3 + ID_LENGTH]).is_err());
        assert!(next_list(&a.rest[..a.rest.len() - 1]).is_none());
        b[0] = 2;
        assert!(decode(&b).is_err());
        assert!(decode(&[]).is_err());
    }

    #[test]
    fn hosts_beyond_are_named_once() {
        let (me, own) = (id(0), [id(1), id(2)]);
        let mut a = Announcer::default();
        assert!(a.set(t(0), id(1), &[me, id(2), id(5)]));
        assert!(!a.set(t(0), id(1), &[me, id(2), id(5)]));
        a.set(t(1), id(2), &[me, id(1), id(5), id(6)]);
        // Not a link.
        a.set(t(1), id(9), &[id(7)]);
        a.beyond = a.beyond(&me, &own, t(0));
        assert_eq!(a.beyond, [(id(5), id(1)), (id(6), id(2))].into());
        // A host moves to another link when its own goes stale or drops it.
        assert_eq!(
            a.beyond(&me, &own, t(1)),
            [(id(5), id(2)), (id(6), id(2))].into()
        );
        // It stays where it is while that holds.
        a.beyond.insert(id(5), id(2));
        assert_eq!(a.beyond(&me, &own, t(0)), a.beyond);
    }

    #[test]
    fn sustained_change_backs_off() {
        let mut a = Announcer::default();
        let told = [id(1)];
        a.told.insert(id(1));
        let mut now = t(0);
        let mut gaps = Vec::new();
        for _ in 0..8 {
            let at = a.change(now, told.into_iter());
            gaps.push((at - now).as_secs());
            a.spread(at);
            now = at;
        }
        assert_eq!(gaps, [1, 1, 2, 4, 8, 16, 16, 16]);
        // A new link doesn't wait.
        assert_eq!(a.change(now, [id(2)].into_iter()), now + ANNOUNCE_DELAY);
        // Quiet ends it.
        let later = now + ANNOUNCE_MAX_WAIT * 3;
        assert_eq!(a.change(later, told.into_iter()), later + ANNOUNCE_DELAY);
    }

    #[test]
    fn size_is_bounded() {
        let own: Vec<ID> = (0..100).map(id).collect();
        let mut a = Announcer::default();
        for i in 0..100 {
            let list: Vec<ID> = (0..64).map(|k| id(1000 + 64 * i + k)).collect();
            a.set(t(0), id(i), &list);
        }
        let beyond = a.beyond(&id(999), listed(&own), t(0));
        let mut b = Vec::new();
        encode(&mut b, &own, beyond.into_iter());
        let a = decode(&b).unwrap();
        assert!(!a.complete);
        assert_eq!(a.own.len(), MAX_ANNOUNCED_LINKS);
        let ids: usize = lists(a.rest).iter().map(|(_, l)| 1 + l.len()).sum();
        assert_eq!(a.own.len() + ids, MAX_ANNOUNCED_IDS);
        assert!(b.len() <= 3 + MAX_ANNOUNCED_IDS * ID_LENGTH + MAX_ANNOUNCED_LINKS);
    }
}
