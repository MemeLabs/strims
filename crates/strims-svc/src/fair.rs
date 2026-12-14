// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Fair admission: the connections the servers hold, and the requests
//! they hold open, are shared among clients by source, so no client keeps
//! the others out.
//!
//! A source is a client's IPv4 address, or its IPv6 address's /64. A
//! [`Fair`] table holds at most its bound in all, and at most its
//! per-source bound from one source. A connection is pending until its
//! request head is read, or its TLS handshake picks HTTP/2. A newcomer:
//!
//! - from a source at its bound pushes out that source's oldest pending
//!   entry, or is refused when it holds none;
//! - past the table's bound pushes out an entry of a source holding more
//!   than its own does: the oldest pending entry of the busiest of those
//!   that hold one, else the newest of the busiest. It is refused when no
//!   source holds more. Ties go to the lowest source.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use tokio::sync::oneshot;

use crate::http2;

/// The most bytes a connection holds at worst: an HTTP/2 connection's
/// queued answers, and its buffers besides.
const CONNECTION_BYTES: u64 = http2::MAX_STREAMS as u64 * http2::SEND_BUFFER as u64 + 64 * 1024;

/// The bound when neither the open-file limit nor the memory is known.
const FALLBACK: u64 = 1024;

/// The per-source bound by default: room for the players behind a
/// carrier's NAT.
pub const DEFAULT_PER_SOURCE: usize = 64;

/// A client's source: its IPv4 address, or its IPv6 address's /64.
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
            IpAddr::V6(a) => Source::V6((u128::from(a) >> 64) as u64),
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
    /// What makes room for a newcomer from `source`.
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
        let rank = |(s, h): &(&Source, &Held)| (h.all.len(), Reverse(**s));
        let busier = || self.sources.iter().filter(|(_, h)| h.all.len() > held);
        let pending = busier()
            .filter(|(_, h)| !h.pending.is_empty())
            .max_by_key(rank)
            .and_then(|(_, h)| h.pending.first());
        let newest = || busier().max_by_key(rank).and_then(|(_, h)| h.all.last());
        match pending.or_else(newest) {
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

/// The most connections the servers hold under an open-file limit of
/// `files` and a memory limit of `memory` bytes, each `None` when
/// unknown: half the files, the other half left to the node and the
/// store, and a quarter of the memory at [`CONNECTION_BYTES`] each.
pub(crate) fn budget(files: Option<u64>, memory: Option<u64>) -> usize {
    let by_files = files.map(|f| f / 2);
    let by_memory = memory.map(|m| m / 4 / CONNECTION_BYTES);
    let n = match (by_files, by_memory) {
        (Some(f), Some(m)) => f.min(m),
        (Some(n), None) | (None, Some(n)) => n,
        (None, None) => FALLBACK,
    };
    usize::try_from(n).unwrap_or(usize::MAX).max(1)
}

/// [`budget`] under this process's open-file limit and memory.
pub(crate) fn resource_budget() -> usize {
    let files = rustix::process::getrlimit(rustix::process::Resource::Nofile).current;
    budget(files, memory_limit())
}

/// The process's cgroup's memory limit, else the machine's memory.
fn memory_limit() -> Option<u64> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok();
    let limit = cgroup.as_deref().and_then(cgroup_path).and_then(|path| {
        let max = std::fs::read_to_string(format!("/sys/fs/cgroup{path}/memory.max")).ok()?;
        max.trim().parse().ok()
    });
    limit.or_else(|| mem_total(&std::fs::read_to_string("/proc/meminfo").ok()?))
}

/// The cgroup v2 path in `/proc/self/cgroup`'s text.
fn cgroup_path(cgroup: &str) -> Option<&str> {
    cgroup.lines().find_map(|l| l.strip_prefix("0::"))
}

/// The bytes of `MemTotal` in `/proc/meminfo`'s text.
fn mem_total(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    kib.checked_mul(1024)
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
    fn past_the_bound_the_busiest_sources_oldest_pending_entry_goes_first() {
        let f = Fair::new(6, 4);
        let mut busiest = hold(&f, v4(1), false, 3);
        let mut pending = hold(&f, v4(2), true, 2);
        let mut newcomer = hold(&f, v4(3), false, 1);
        // .1 is busier, but holds nothing pending.
        assert!(f.admit(v4(4), true).is_some());
        assert!(evicted(&mut busiest).is_empty());
        assert_eq!(evicted(&mut pending), [0]);
        assert!(evicted(&mut newcomer).is_empty());
    }

    #[test]
    fn past_the_bound_with_none_pending_the_busiest_sources_newest_entry_goes() {
        let f = Fair::new(5, 4);
        let mut busiest = hold(&f, v4(1), false, 3);
        let mut other = hold(&f, v4(2), false, 2);
        assert!(f.admit(v4(3), false).is_some());
        assert_eq!(evicted(&mut busiest), [2]);
        assert!(evicted(&mut other).is_empty());
    }

    #[test]
    fn past_the_bound_a_newcomer_from_a_source_none_outholds_is_refused() {
        let f = Fair::new(4, 4);
        let mut a = hold(&f, v4(1), true, 2);
        let mut b = hold(&f, v4(2), true, 2);
        assert!(f.admit(v4(2), true).is_none());
        assert!(f.admit(v4(1), true).is_none());
        assert!(evicted(&mut a).is_empty() && evicted(&mut b).is_empty());
        // A source holding fewer pushes out the lowest source's.
        assert!(f.admit(v4(3), true).is_some());
        assert_eq!(evicted(&mut a), [0]);
        assert!(evicted(&mut b).is_empty());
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
    fn sources_are_ipv4_addresses_and_ipv6_64s() {
        let mapped = IpAddr::V6(Ipv4Addr::new(10, 0, 0, 1).to_ipv6_mapped());
        assert_eq!(Source::of(mapped), Source::of(v4(1)));
        assert_ne!(Source::of(v4(1)), Source::of(v4(2)));
        let a: Ipv6Addr = "2001:db8:1:2::1".parse().unwrap();
        let b: Ipv6Addr = "2001:db8:1:2:ffff::9".parse().unwrap();
        let c: Ipv6Addr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(Source::of(a.into()), Source::of(b.into()));
        assert_ne!(Source::of(a.into()), Source::of(c.into()));
    }

    #[test]
    fn the_budget_takes_half_the_files_and_a_quarter_of_the_memory() {
        let gib = 1 << 30;
        assert_eq!(budget(Some(1024), None), 512);
        // 4 GiB: 1 GiB at 1.0625 MiB a connection.
        assert_eq!(budget(Some(1 << 20), Some(4 * gib)), 963);
        assert_eq!(budget(Some(1024), Some(64 * gib)), 512);
        assert_eq!(budget(None, None), 1024);
        assert_eq!(budget(Some(1), Some(0)), 1);
    }

    #[test]
    fn memory_limits_parse_from_procfs() {
        assert_eq!(
            cgroup_path("0::/kubepods/pod1/c1\n"),
            Some("/kubepods/pod1/c1")
        );
        assert_eq!(cgroup_path("1:name=systemd:/\n"), None);
        let meminfo = "MemTotal:       61432104 kB\nMemFree:  1 kB\n";
        assert_eq!(mem_total(meminfo), Some(61_432_104 * 1024));
        assert_eq!(mem_total("MemFree: 1 kB\n"), None);
    }
}
