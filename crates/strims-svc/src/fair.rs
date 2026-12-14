// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Fair admission: the connections a server holds, and the requests the
//! servers hold open, are shared among clients by source, so no client
//! keeps the others out.
//!
//! A source is a client's IPv4 address, or its IPv6 address's /48, a
//! site's prefix: like the clients behind a carrier's IPv4 NAT, those in
//! one /48 share its bound. A [`Fair`] table holds at most its bound in
//! all, and at most its per-source bound from one source. A connection's
//! entry is pending until it makes a request. A newcomer:
//!
//! - from a source at its bound pushes out that source's oldest pending
//!   entry, or is refused when it holds none;
//! - past the table's bound pushes out an entry of the busiest source, if
//!   that holds at least two more than the newcomer's: its oldest pending
//!   entry, else its newest. Of equally busy sources, the one with the
//!   newest entry pays. Otherwise the newcomer is refused.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use tokio::sync::oneshot;

/// The most connections a server holds by default.
pub const DEFAULT_MAX_CONNECTIONS: usize = 1024;

/// The per-source bound by default: room for the players behind a
/// carrier's NAT.
pub const DEFAULT_PER_SOURCE: usize = 64;

/// A client's source: its IPv4 address, or its IPv6 address's /48.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Source {
    V4(u32),
    V6(u64),
}

impl Source {
    /// The source of a client at `ip`; an IPv4-mapped IPv6 address is its
    /// IPv4 address's.
    pub(crate) fn of(ip: IpAddr) -> Source {
        match ip.to_canonical() {
            IpAddr::V4(a) => Source::V4(u32::from(a)),
            IpAddr::V6(a) => Source::V6((u128::from(a) >> 80) as u64),
        }
    }
}

/// A source's entries, by id: all of them, and those pending.
#[derive(Default)]
struct Held {
    all: BTreeSet<u64>,
    pending: BTreeSet<u64>,
}

struct Entry {
    source: Source,
    /// Dropped with the entry, which completes its owner's [`Evicted`].
    _evict: oneshot::Sender<()>,
}

/// What makes room for a newcomer.
#[derive(Debug, PartialEq, Eq)]
enum Choice {
    Admit,
    Evict(u64),
    Refuse,
}

struct Table {
    max: usize,
    per_source: usize,
    /// The next entry's id: ids grow with admission.
    next: u64,
    entries: BTreeMap<u64, Entry>,
    sources: BTreeMap<Source, Held>,
}

impl Table {
    /// What makes room for a newcomer from `source`. The scan over the
    /// sources is bounded by the table's.
    fn choose(&self, source: Source) -> Choice {
        let own = self.sources.get(&source);
        let held = own.map_or(0, |h| h.all.len());
        if held >= self.per_source {
            return match own.and_then(|h| h.pending.first()) {
                Some(&id) => Choice::Evict(id),
                None => Choice::Refuse,
            };
        }
        if self.entries.len() < self.max {
            return Choice::Admit;
        }
        let busiest = self
            .sources
            .values()
            .max_by_key(|h| (h.all.len(), h.all.last().copied()))
            .filter(|h| h.all.len() >= held.saturating_add(2));
        match busiest.and_then(|h| h.pending.first().or_else(|| h.all.last())) {
            Some(&id) => Choice::Evict(id),
            None => Choice::Refuse,
        }
    }

    fn insert(&mut self, source: Source, pending: bool) -> (u64, oneshot::Receiver<()>) {
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        let (tx, rx) = oneshot::channel();
        self.entries.insert(id, Entry { source, _evict: tx });
        let held = self.sources.entry(source).or_default();
        held.all.insert(id);
        if pending {
            held.pending.insert(id);
        }
        (id, rx)
    }

    fn remove(&mut self, id: u64) -> Option<Entry> {
        let entry = self.entries.remove(&id)?;
        if let Some(held) = self.sources.get_mut(&entry.source) {
            held.all.remove(&id);
            held.pending.remove(&id);
            if held.all.is_empty() {
                self.sources.remove(&entry.source);
            }
        }
        Some(entry)
    }

    fn routed(&mut self, id: u64) {
        let source = self.entries.get(&id).map(|e| e.source);
        if let Some(held) = source.and_then(|s| self.sources.get_mut(&s)) {
            held.pending.remove(&id);
        }
    }
}

/// Entries shared fairly among sources.
pub(crate) struct Fair {
    table: RefCell<Table>,
}

impl Fair {
    /// A table of at most `max` entries, and `per_source` from a source.
    pub(crate) fn new(max: usize, per_source: usize) -> Rc<Fair> {
        Rc::new(Fair {
            table: RefCell::new(Table {
                max,
                per_source: per_source.min(max),
                next: 0,
                entries: BTreeMap::new(),
                sources: BTreeMap::new(),
            }),
        })
    }

    /// An entry for a newcomer from `ip`, pending if `pending`, unless it
    /// is refused; another's entry may make room.
    pub(crate) fn admit(self: &Rc<Self>, ip: IpAddr, pending: bool) -> Option<(Ticket, Evicted)> {
        let source = Source::of(ip);
        let mut table = self.table.borrow_mut();
        match table.choose(source) {
            Choice::Refuse => {
                tracing::debug!(?source, "refused: its source holds its share");
                return None;
            }
            Choice::Evict(id) => {
                if let Some(e) = table.remove(id) {
                    tracing::debug!(source = ?e.source, for_source = ?source, "an entry made room");
                }
            }
            Choice::Admit => {}
        }
        let (id, rx) = table.insert(source, pending);
        let ticket = Ticket {
            fair: self.clone(),
            id,
        };
        Some((ticket, Evicted(Some(rx))))
    }

    /// Drops every entry: each owner's [`Evicted`] completes.
    pub(crate) fn close(&self) {
        let mut table = self.table.borrow_mut();
        table.entries.clear();
        table.sources.clear();
    }

    /// The entries held.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.table.borrow().entries.len()
    }
}

/// Its owner's entry, removed when dropped.
pub(crate) struct Ticket {
    fair: Rc<Fair>,
    id: u64,
}

impl Ticket {
    /// Marks the entry no longer pending.
    pub(crate) fn routed(&self) {
        self.fair.table.borrow_mut().routed(self.id);
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.fair.table.borrow_mut().remove(self.id);
    }
}

/// Completes once the table drops its entry: pushed out for a newcomer,
/// or closed. It stays complete.
pub(crate) struct Evicted(Option<oneshot::Receiver<()>>);

impl Future for Evicted {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if let Some(rx) = &mut self.0 {
            if Pin::new(rx).poll(cx).is_pending() {
                return Poll::Pending;
            }
            self.0 = None;
        }
        Poll::Ready(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::net::{Ipv4Addr, Ipv6Addr};

    use futures_util::FutureExt;

    use super::*;

    fn v4(last: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, last))
    }

    fn v6(addr: &str) -> IpAddr {
        IpAddr::V6(addr.parse::<Ipv6Addr>().unwrap())
    }

    /// Admits `n` entries from `ip`, pending if `pending`.
    fn hold(f: &Rc<Fair>, ip: IpAddr, pending: bool, n: usize) -> Vec<(Ticket, Evicted)> {
        (0..n).map(|_| f.admit(ip, pending).unwrap()).collect()
    }

    /// The indices of `held`'s entries evicted.
    fn evicted(held: &mut [(Ticket, Evicted)]) -> Vec<usize> {
        let mut out = Vec::new();
        for (i, (_, e)) in held.iter_mut().enumerate() {
            if e.now_or_never().is_some() {
                out.push(i);
            }
        }
        out
    }

    #[test]
    fn a_source_at_its_bound_pushes_out_its_own_oldest_pending_entry() {
        let f = Fair::new(100, 3);
        let mut held = hold(&f, v4(1), false, 1);
        held.extend(hold(&f, v4(1), true, 2));
        let _newcomer = f.admit(v4(1), true).unwrap();
        assert_eq!(evicted(&mut held), [1]);
        assert_eq!(f.len(), 3);
    }

    #[test]
    fn a_source_at_its_bound_with_none_pending_is_refused() {
        let f = Fair::new(100, 2);
        let mut held = hold(&f, v4(1), true, 2);
        for (t, _) in &held {
            t.routed();
        }
        assert!(f.admit(v4(1), true).is_none());
        assert!(evicted(&mut held).is_empty());
        assert!(f.admit(v4(2), true).is_some());
    }

    #[test]
    fn past_the_bound_the_busiest_source_pays_though_others_are_pending() {
        let f = Fair::new(5, 4);
        // A client holding established connections, and another
        // mid-handshake.
        let mut busiest = hold(&f, v4(1), false, 3);
        let mut pending = hold(&f, v4(2), true, 2);
        let _newcomer = f.admit(v4(3), true).unwrap();
        assert_eq!(evicted(&mut busiest), [2]);
        assert!(evicted(&mut pending).is_empty());
    }

    #[test]
    fn the_busiest_source_loses_its_oldest_pending_entry_first() {
        let f = Fair::new(4, 4);
        let mut busiest = hold(&f, v4(1), true, 3);
        busiest.first().unwrap().0.routed();
        let _other = f.admit(v4(2), false).unwrap();
        let _newcomer = f.admit(v4(3), true).unwrap();
        assert_eq!(evicted(&mut busiest), [1]);
    }

    #[test]
    fn a_source_holding_one_more_than_the_newcomers_keeps_its_entries() {
        let f = Fair::new(3, 3);
        let mut a = hold(&f, v4(1), false, 2);
        let mut b = hold(&f, v4(2), false, 1);
        // One of A's for B's newcomer would only swap their shares.
        assert!(f.admit(v4(2), true).is_none());
        assert!(f.admit(v4(1), true).is_none());
        assert!(evicted(&mut a).is_empty() && evicted(&mut b).is_empty());
        // A source holding none takes one of A's.
        let _newcomer = f.admit(v4(3), true).unwrap();
        assert_eq!(evicted(&mut a), [1]);
    }

    #[test]
    fn of_equally_busy_sources_the_one_with_the_newest_entry_pays() {
        let f = Fair::new(4, 4);
        let mut first = hold(&f, v4(1), false, 2);
        let mut later = hold(&f, v6("2001:db8::1"), false, 2);
        let _newcomer = f.admit(v4(3), true).unwrap();
        assert!(evicted(&mut first).is_empty());
        assert_eq!(evicted(&mut later), [1]);
        // Now the IPv4 source is the busiest, with the newest entry among
        // those holding two.
        let _another = f.admit(v4(4), true).unwrap();
        assert_eq!(evicted(&mut first), [1]);
    }

    #[test]
    fn a_dropped_ticket_frees_its_place_and_a_routed_one_isnt_pending() {
        let f = Fair::new(2, 2);
        let (first, _) = f.admit(v4(1), true).unwrap();
        let (_second, _e) = f.admit(v4(1), true).unwrap();
        first.routed();
        drop(first);
        assert_eq!(f.len(), 1);
        let mut third = hold(&f, v4(1), false, 1);
        // The second is the pending one left to push out.
        assert!(f.admit(v4(1), true).is_some());
        assert!(evicted(&mut third).is_empty());
    }

    #[test]
    fn closing_evicts_every_entry() {
        let f = Fair::new(10, 10);
        let mut held = hold(&f, v4(1), true, 3);
        f.close();
        assert_eq!(evicted(&mut held), [0, 1, 2]);
        assert_eq!(f.len(), 0);
        drop(held);
        assert_eq!(f.len(), 0);
    }

    #[test]
    fn sources_are_ipv4_addresses_and_ipv6_48s() {
        let mapped = IpAddr::V6(Ipv4Addr::new(10, 0, 0, 1).to_ipv6_mapped());
        assert_eq!(Source::of(mapped), Source::of(v4(1)));
        assert_ne!(Source::of(v4(1)), Source::of(v4(2)));
        let a = v6("2001:db8:1:2::1");
        let b = v6("2001:db8:1:ffff:ffff::9");
        let c = v6("2001:db8:2::1");
        assert_eq!(Source::of(a), Source::of(b));
        assert_ne!(Source::of(a), Source::of(c));
    }
}
