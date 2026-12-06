// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A run's tables (`STRIMS_SIM_OUT=<dir>`, [`Report::write_tables`]): its
//! first swarm second by second, every read and its viewers' stalls, its
//! push trees' changes, finer bins with the uplinks' queues, every hybrid
//! swarm's hosts' upload meter samples beside their uplinks, with `nodes`
//! each node's bins
//! (`node_bins`) and channels with each peer at each transfer sample
//! (`peer_samples`), its timed events and its
//! forecast logs, its hosts' timers as they fired (`timers`, with
//! [`Scenario::timer_log`](crate::Scenario::timer_log)), its hosts' links'
//! writes, reads and readings (`link_writes`, `link_reads`, `link_samples`,
//! with [`Scenario::link_log`](crate::Scenario::link_log)), its hosts' data
//! channels' SCTP packets and timers (`sctp_events`, with
//! [`Scenario::sctp_log`](crate::Scenario::sctp_log)), and a testbed
//! run's TCP sockets (`sockets`,
//! [`Report::sockets`], which a sim run has none of), as CSV files
//! each with a `<table>.schema.json` of its columns'
//! names and types, for `hack/sim-db` to load without guessing them. Times
//! are true time, in ms (µs for `events`) from the swarm's stream start.
//!
//! Each table's grain, keys and columns, every column's type, unit and
//! meaning, are `crates/strims-wan/fields.toml`'s (its `tables` and
//! `columns`), which `hack/sim-db`'s catalog reads, and which
//! `crate::fields` makes into the names this module writes.
//!
//! `series_meta.json` holds the first swarm's `seed` (its host) and
//! `streams` (its stream count: the streams of the parents table and of
//! the logs run from 0 below it, whether or not a table has rows of each),
//! the stream's `rate`, `chunk`, `frame` and `secs`, the seed's `seed_up`
//! steps and the viewers' `viewer_up` as the series has them, the number
//! of `seconds`, the bins' `bin_ms`, the hostile viewers' numbers
//! (`hostile`), and the forecast samples and parent changes the nodes'
//! caps left out (`forecasts_lost`, `parents_lost`: every host's, summed);
//! with `STRIMS_SIM_SPEC=1`, the held log's, the HAVE log's and the request
//! log's (`held_lost`, `haves_lost`, `asks_lost`: requests, each with its
//! rivals). With it too, the seed log's decisions and sends its caps left
//! out are `seed_log_lost`, with the timer log the timers its logs'
//! caps left out, every host's, `timers_lost`, and with the link log the
//! records its logs' caps left out, every host's, `link_log_lost`. With
//! `STRIMS_SIM_PARENT_CHECKS=1`, the `parent_checks` table, and the tap's
//! events of any kind the nodes' buffers left out (`parent_checks_lost`);
//! with `STRIMS_SIM_DECISIONS=1`, the `decisions` table
//! ([`crate::decisions`]), which the run writes into its directory
//! ([`Scenario::decisions`]) as it goes, and those events again
//! (`decisions_lost`).
//!
//! The runners' counters reach the bins from the nodes themselves
//! (`NodeConfig::stats_bins`), read at each edge before the node's first
//! pass past it and handed over with each sample, so the bins see them
//! without the run sampling more often than [`Scenario::stats_every`]. The
//! network's come from the run loop. Fields a run doesn't have (the
//! network's outside WAN mode, a node's in bins it has no reading at both
//! edges of, a quantile of no waits) are empty: `NULL` to `hack/sim-db`.
//!
//! The nodes' logs (`forecast`, `arrivals`, `haves`, `asks`) come with each
//! sample too, and what a node logged since its last one, with its
//! counters (the row's), as it goes (`NodeConfig::last_metrics`): at its
//! crash or abrupt departure, and for one that departed gracefully, which
//! no sample asks after it left, once the run ends. A node that crashes
//! leaves its requests still open unrecorded. A departed host's bins end
//! at its last sample. The seed's log, its `seed_decisions` and
//! `seed_sends`, comes the same way, and so do its links' path probes
//! (`path_probes`). Those logs but the path probes, and the parent log
//! (`parents`), are the legacy controller's: under another
//! ([`Scenario::controller`](crate::Scenario::controller)) their tables
//! are written empty, with their columns. So are the legacy controller's
//! counters in the other tables (the push and scheduler counters of
//! `seconds`, `bins` and `node_bins`, a peer's queues and request window
//! in `peer_samples`, a node's push subscriptions, the requests it
//! answered and its seed's budget in `meter_samples`): their fields are
//! empty there, or -1 where the table writes none so.
//!
//! [`Scenario::stats_every`]: crate::Scenario::stats_every
//! [`Scenario::decisions`]: crate::Scenario::decisions

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use strims_base::stats::{WaitHistogram, sketch};
use strims_wan::playout::{self, DELAYS_MS};
use strims_wan::vocab::Kind;

use crate::fields::{Column, JsonRow, MetaInt, MetaInts, MetaJson, MetaText, Ty, ZSTD, cols};
use crate::report::{
    HostReport, HostRow, NODE_BIN_COUNTERS, NodeBinRecord, PacketRecord, Report, ViewerReport,
};
use crate::spec::{Departure, Fault, HostClass, HostIx, SwarmSpec};
use crate::stats::SeedSample;
pub use crate::wan::UP_COUNTERS;

/// How much of a [`Table`]'s CSV it holds before writing it to its file.
const SPILL: usize = 1 << 20;

/// Where a [`Table`]'s rows go: its file, or a zstd stream onto it.
enum Sink {
    Plain(File),
    Zstd(zstd::stream::write::Encoder<'static, File>),
}

impl Sink {
    fn write_all(&mut self, b: &[u8]) -> io::Result<()> {
        match self {
            Sink::Plain(f) => io::Write::write_all(f, b),
            Sink::Zstd(z) => io::Write::write_all(z, b),
        }
    }

    /// Ends the stream: a zstd frame's last block and its checksum.
    fn finish(self) -> io::Result<()> {
        match self {
            Sink::Plain(_) => Ok(()),
            Sink::Zstd(z) => z.finish().map(drop),
        }
    }
}

/// `<name>.csv` in `dir`, or `<name>.csv.zst` for a table of [`ZSTD`].
fn sink(dir: &Path, name: &str) -> io::Result<Sink> {
    if ZSTD.contains(&name) {
        let file = File::create(dir.join(format!("{name}.csv.zst")))?;
        Ok(Sink::Zstd(zstd::stream::write::Encoder::new(file, 0)?))
    } else {
        Ok(Sink::Plain(File::create(dir.join(format!("{name}.csv")))?))
    }
}

/// A table's CSV as a run wrote it: `<name>.csv`, or `<name>.csv.zst`
/// decompressed.
pub fn read_table(dir: &Path, name: &str) -> io::Result<String> {
    let z = dir.join(format!("{name}.csv.zst"));
    if z.exists() {
        let csv = zstd::stream::decode_all(File::open(z)?)?;
        return String::from_utf8(csv).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
    }
    std::fs::read_to_string(dir.join(format!("{name}.csv")))
}

/// One table being written: its columns, and its rows as CSV, which go to
/// its file as the table fills, a MiB at a time ([`SPILL`]): a long or
/// overloaded run's logs come to gigabytes of CSV, more than their records
/// take. [`Table::finish`] writes the rest and `<name>.schema.json`.
pub(crate) struct Table {
    name: &'static str,
    cols: Vec<(String, Ty)>,
    dir: PathBuf,
    file: Sink,
    /// The rows not written yet.
    csv: String,
    /// The first write that failed: [`Table::finish`] returns it, and
    /// nothing is written after it.
    failed: Option<io::Error>,
}

impl Table {
    /// Creates the table's file in `dir` ([`ZSTD`]), its header the first
    /// line.
    pub fn new<C: Column>(dir: &Path, cols: &[C]) -> io::Result<Table> {
        let name = C::TABLE;
        let cols: Vec<(String, Ty)> = cols
            .iter()
            .map(|&c| (c.name().to_owned(), c.ty()))
            .collect();
        let file = sink(dir, name)?;
        let mut csv = String::new();
        let header: Vec<&str> = cols.iter().map(|(n, _)| n.as_str()).collect();
        csv.push_str(&header.join(","));
        csv.push('\n');
        Ok(Table {
            name,
            cols,
            dir: dir.to_owned(),
            file,
            csv,
            failed: None,
        })
    }

    /// Appends a row of integers, `None` an empty field (`NULL` to
    /// `hack/sim-db`).
    pub fn opt_ints(&mut self, row: &[Option<i64>]) {
        for (i, x) in row.iter().enumerate() {
            if i > 0 {
                self.csv.push(',');
            }
            if let Some(x) = x {
                let _ = write!(self.csv, "{x}");
            }
        }
        self.end_row();
    }

    /// Appends a row of fields, `None` an empty field.
    pub fn opt_fields<D: std::fmt::Display>(&mut self, row: &[Option<D>]) {
        for (i, x) in row.iter().enumerate() {
            if i > 0 {
                self.csv.push(',');
            }
            if let Some(x) = x {
                let _ = write!(self.csv, "{x}");
            }
        }
        self.end_row();
    }

    /// Appends a row of integers.
    pub fn ints(&mut self, row: &[i64]) {
        for (i, x) in row.iter().enumerate() {
            if i > 0 {
                self.csv.push(',');
            }
            let _ = write!(self.csv, "{x}");
        }
        self.end_row();
    }

    /// Appends a row already formatted as CSV fields.
    pub fn fields(&mut self, row: &[String]) {
        self.csv.push_str(&row.join(","));
        self.end_row();
    }

    /// Ends a row, and writes the rows held once they come to [`SPILL`].
    fn end_row(&mut self) {
        self.csv.push('\n');
        if self.csv.len() >= SPILL {
            self.flush();
        }
    }

    /// Writes the rows held to the file, unless a write failed before.
    fn flush(&mut self) {
        if self.failed.is_none()
            && let Err(e) = self.file.write_all(self.csv.as_bytes())
        {
            self.failed = Some(e);
        }
        self.csv.clear();
    }

    /// Writes the rows not written yet, then `<name>.schema.json`; the
    /// first write that failed, if one did.
    pub fn finish(mut self) -> io::Result<()> {
        self.flush();
        if let Some(e) = self.failed.take() {
            return Err(e);
        }
        self.file.finish()?;
        let cols: Vec<String> = self
            .cols
            .iter()
            .map(|(n, c)| format!("{{\"name\":\"{n}\",\"type\":\"{}\"}}", c.sql()))
            .collect();
        std::fs::write(
            self.dir.join(format!("{}.schema.json", self.name)),
            format!("{{\"columns\":[{}]}}\n", cols.join(",")),
        )
    }
}

/// `at` in ms from `start`, negative before it.
pub(crate) fn ms_since(at: Duration, start: Duration) -> i64 {
    match at.checked_sub(start) {
        Some(d) => d.as_millis() as i64,
        None => -(start.saturating_sub(at).as_millis() as i64),
    }
}

/// Text for a CSV field: names here carry no commas, quotes or newlines.
fn text(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, ',' | '"' | '\n' | '\r'))
        .collect()
}

/// A node's counters in the bins beyond the series': requests timed out and chunks wasted, answers a
/// full queue refused (`answers_refused`) and answers dropped at write time
/// (`answers_dropped`, ppspp's `DataDropped`), parents replaced
/// (`switched`), parents lost to their closing the subscription (`shed`)
/// and subscribers closed for a saturated uplink (`sheds_sent`), outbound
/// message bytes by kind, payloads and those of HAVEs alone (from the
/// node's [`NODE_BIN_COUNTERS`]), then stream messages that lost a packet
/// and packets lost (the network's [`UP_COUNTERS`]).
pub const NODE_COLS: [&str; 22] = [
    "timeouts",
    "wasted",
    "answers_refused",
    "answers_dropped",
    "switched",
    "shed",
    "sheds_sent",
    "have_bytes",
    "ack_bytes",
    "request_bytes",
    "announce_bytes",
    "stream_bytes",
    "session_bytes",
    "ping_bytes",
    "header_bytes",
    "integrity_bytes",
    "push_read_bytes",
    "data_bytes",
    "payloads",
    "have_only_payloads",
    "retransmits",
    "drops",
];

/// What a bin's waits give: pushes written and answers sent in it, and the
/// p50 and p99 of their waits (empty without any).
pub const WAIT_COLS: [&str; 6] = [
    "push_waits",
    "push_wait_p50_ms",
    "push_wait_p99_ms",
    "answer_waits",
    "answer_wait_p50_ms",
    "answer_wait_p99_ms",
];

/// The window model's acknowledgements alone through a host's uplink, as
/// [`UP_COUNTERS`] names them: TCP's pure ACKs and the data channels'
/// SACKs, packets and wire bytes of each. The row's `packets_ack` and
/// `up_acks` count both kinds, over the whole run and every host.
pub const ACK_COLS: [&str; 4] = [
    "up_ack_packets",
    "up_ack_bytes",
    "up_sack_packets",
    "up_sack_bytes",
];

/// The `bins` table's columns ([`Report::write_tables`]).
pub(crate) fn bin_cols() -> Vec<cols::Bins> {
    let mut cols: Vec<cols::Bins> = [
        cols::Bins::Bin,
        cols::Bins::TMs,
        cols::Bins::Present,
        cols::Bins::Hits,
        cols::Bins::Misses,
        cols::Bins::Pruned,
        cols::Bins::Parents,
        cols::Bins::ViewerOvh,
        cols::Bins::ViewerUpBytes,
        cols::Bins::ViewerUpPackets,
        cols::Bins::ViewerSmallPackets,
        cols::Bins::Capacity,
        cols::Bins::Busy,
        cols::Bins::Avail,
        cols::Bins::Copies,
        cols::Bins::Sent,
        cols::Bins::Pushed,
        cols::Bins::SeedOvh,
        cols::Bins::SeedUpBytes,
        cols::Bins::SeedUpPackets,
        cols::Bins::SeedSmallPackets,
    ]
    .to_vec();
    for who in cols::Bins::WHO_OF_WHO_COUNTER {
        cols.extend(
            NODE_COLS
                .iter()
                .chain(&WAIT_COLS)
                .map(|c| cols::Bins::who_counter(who, c)),
        );
    }
    for who in cols::Bins::WHO_OF_WHO_WINDOW_CUTS {
        cols.push(cols::Bins::who_window_cuts(who));
        cols.push(cols::Bins::who_rtos(who));
    }
    for who in cols::Bins::WHO_OF_WHO_COUNTER {
        cols.extend(ACK_COLS.iter().map(|c| cols::Bins::who_counter(who, c)));
    }
    cols.push(cols::Bins::BudgetCapacity);
    cols.push(cols::Bins::SeedUpQueueMs);
    cols.push(cols::Bins::SeedUpQueueBytes);
    cols
}

/// The `node_bins` table's columns: a node's in one bin.
pub(crate) fn node_bin_cols() -> Vec<cols::NodeBins> {
    let mut cols: Vec<cols::NodeBins> = [
        cols::NodeBins::Bin,
        cols::NodeBins::TMs,
        cols::NodeBins::Node,
        cols::NodeBins::Viewer,
        cols::NodeBins::Hits,
        cols::NodeBins::Misses,
        cols::NodeBins::Pruned,
        cols::NodeBins::Parents,
        cols::NodeBins::Ovh,
        cols::NodeBins::UpBytes,
        cols::NodeBins::UpPackets,
        cols::NodeBins::SmallPackets,
    ]
    .to_vec();
    cols.extend(
        NODE_COLS
            .iter()
            .chain(&WAIT_COLS)
            .map(cols::NodeBins::counter),
    );
    cols.push(cols::NodeBins::WindowCuts);
    cols.push(cols::NodeBins::Rtos);
    cols.extend(ACK_COLS.iter().map(cols::NodeBins::counter));
    cols.push(cols::NodeBins::UpQueueMs);
    cols.push(cols::NodeBins::UpQueueBytes);
    cols.push(cols::NodeBins::OfferedBytes);
    cols.push(cols::NodeBins::OfferedPackets);
    cols.push(cols::NodeBins::OfferedBurstBytes);
    cols
}

/// The window `node_bins`' `offered_burst_bytes` takes its most over.
pub const OFFER_BURST: strims_base::time::Duration = strims_base::time::Duration::from_millis(10);

/// What `offers` ([`WanHostReport::offers`]: each offer's time since the
/// run's start, IP bytes and packets) put in each of `bins` bins of
/// `width` from `start`: the bytes and packets offered in it, and the most
/// bytes offered in any [`OFFER_BURST`] within it (over each window that
/// starts at one of its offers, cut at the bin's end).
///
/// [`WanHostReport::offers`]: crate::report::WanHostReport::offers
pub fn offer_bins(
    offers: &[(strims_base::time::Duration, u64, u32)],
    start: strims_base::time::Duration,
    width: strims_base::time::Duration,
    bins: usize,
) -> Vec<[u64; 3]> {
    let mut out = vec![[0u64; 3]; bins];
    let w = width.as_nanos().max(1);
    let mut by_bin: Vec<Vec<(strims_base::time::Duration, u64, u32)>> = vec![Vec::new(); bins];
    for &(t, bytes, packets) in offers {
        let ns = (t - start).as_nanos();
        if ns < 0 {
            continue;
        }
        if let Some(b) = usize::try_from(ns / w).ok().and_then(|k| by_bin.get_mut(k)) {
            b.push((t, bytes, packets));
        }
    }
    for (o, b) in out.iter_mut().zip(by_bin.iter_mut()) {
        b.sort_by_key(|&(t, _, _)| t);
        let (mut end, mut sum, mut most) = (0, 0u64, 0u64);
        for &(t, bytes, packets) in b.iter() {
            o[0] += bytes;
            o[1] += u64::from(packets);
            // The window from this offer on, which holds it: what came in
            // it, the offers before this one left out.
            while let Some(&(u, x, _)) = b.get(end)
                && u < t + OFFER_BURST
            {
                sum += x;
                end += 1;
            }
            most = most.max(sum);
            sum -= bytes;
        }
        o[2] = most;
    }
    out
}

/// The `packets` table's columns.
const PACKET_COLS: [cols::Packets; 17] = [
    cols::Packets::Node,
    cols::Packets::N,
    cols::Packets::TUs,
    cols::Packets::SentUs,
    cols::Packets::ArrivedUs,
    cols::Packets::Lost,
    cols::Packets::Peer,
    cols::Packets::Link,
    cols::Packets::Proto,
    cols::Packets::IpBytes,
    cols::Packets::ChargedBytes,
    cols::Packets::Kind,
    cols::Packets::LoOff,
    cols::Packets::HiOff,
    cols::Packets::Resent,
    cols::Packets::Estimated,
    cols::Packets::BacklogBytes,
];

/// Writes the `packets` table into `dir`: each of `hosts`' packets
/// ([`PacketRecord`]), in host order and then in the order its uplink took
/// them (`n`), times in µs from `start` (the stream's start, since the
/// run's). A shaper replay's job writes its rows through it, as a run's
/// tables do.
pub fn write_packets(
    dir: &Path,
    start: strims_base::time::Duration,
    hosts: &[(HostIx, &[PacketRecord])],
) -> io::Result<()> {
    let numbered: Vec<(HostIx, Vec<(u64, &PacketRecord)>)> = hosts
        .iter()
        .map(|&(h, rows)| {
            let rows = rows.iter().enumerate();
            (
                h,
                rows.map(|(n, p)| (u64::try_from(n).unwrap_or(u64::MAX), p))
                    .collect(),
            )
        })
        .collect();
    write_numbered_packets(dir, start, &numbered)
}

/// [`write_packets`] with each row's `n` its own: a shaper replay of some
/// of a node's packets keeps its source's numbers, so the two join on
/// (node, n).
pub fn write_numbered_packets(
    dir: &Path,
    start: strims_base::time::Duration,
    hosts: &[(HostIx, Vec<(u64, &PacketRecord)>)],
) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut t = Table::new(dir, &PACKET_COLS)?;
    let us = |d: strims_base::time::Duration| (d - start).as_micros().to_string();
    let opt = |v: Option<String>| v.unwrap_or_default();
    for (h, rows) in hosts {
        for &(n, p) in rows {
            t.fields(&[
                h.to_string(),
                n.to_string(),
                us(p.at),
                opt(p.sent.map(us)),
                opt(p.arrived.map(us)),
                opt(p.lost.map(|l| l.name().to_owned())),
                opt(p.peer.map(|x| x.to_string())),
                opt(p.link.map(|x| x.to_string())),
                p.proto.name().to_owned(),
                p.ip_bytes.to_string(),
                opt(p.charged_bytes.map(|x| x.to_string())),
                p.kind.name().to_owned(),
                opt(p.range.map(|(lo, _)| lo.to_string())),
                opt(p.range.map(|(_, hi)| hi.to_string())),
                opt(p.resent.map(|x| x.to_string())),
                p.estimated.to_string(),
                opt(p.backlog_bytes.map(|x| x.to_string())),
            ]);
        }
    }
    t.finish()
}

/// Writes the `sctp_events` table into `dir`: each of `hosts`' data
/// channels' associations' events ([`strims_testbed::sctp::SctpEvent`]),
/// in host order, then by peer and link, numbered in each association's
/// order, times in µs from `start` (the stream's start, since the run's).
pub fn write_sctp_events(
    dir: &Path,
    start: strims_base::time::Duration,
    hosts: &[(HostIx, &crate::report::SctpAssocs)],
) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut t = Table::new(
        dir,
        &[
            cols::SctpEvents::Node,
            cols::SctpEvents::Peer,
            cols::SctpEvents::Link,
            cols::SctpEvents::N,
            cols::SctpEvents::TUs,
            cols::SctpEvents::Dir,
            cols::SctpEvents::What,
            cols::SctpEvents::TsnLo,
            cols::SctpEvents::TsnHi,
            cols::SctpEvents::Chunks,
            cols::SctpEvents::DataBytes,
            cols::SctpEvents::PacketBytes,
            cols::SctpEvents::CumTsn,
            cols::SctpEvents::Gaps,
            cols::SctpEvents::CwndBytes,
            cols::SctpEvents::FlightBytes,
            cols::SctpEvents::Estimated,
        ],
    )?;
    let opt = |v: Option<String>| v.unwrap_or_default();
    for (h, assocs) in hosts {
        for ((peer, link), events) in assocs.iter() {
            for (n, e) in events.iter().enumerate() {
                t.fields(&[
                    h.to_string(),
                    peer.to_string(),
                    link.to_string(),
                    n.to_string(),
                    (e.at - start).as_micros().to_string(),
                    opt(e.dir.map(|d| d.name().to_owned())),
                    e.what.name().to_owned(),
                    opt(e.tsn.map(|(lo, _)| lo.to_string())),
                    opt(e.tsn.map(|(_, hi)| hi.to_string())),
                    e.chunks.to_string(),
                    e.data_bytes.to_string(),
                    e.packet_bytes.to_string(),
                    opt(e.cum_tsn.map(|x| x.to_string())),
                    opt(e.gaps.map(|x| x.to_string())),
                    opt(e.cwnd_bytes.map(|x| x.to_string())),
                    opt(e.flight_bytes.map(|x| x.to_string())),
                    e.estimated.to_string(),
                ]);
            }
        }
    }
    t.finish()
}

/// A CSV field that holds `s` whole, quoted where it holds a comma or a
/// quote (a link spec's keys).
fn quoted(s: &str) -> String {
    if s.contains([',', '"']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

/// Writes the `hosts` table into `dir`: each of `hosts`' rows, its host's
/// number and name beside its [`HostRow`]. A shaper replay's job writes
/// its node's through it, as a run's tables do.
pub fn write_hosts(dir: &Path, hosts: &[(HostIx, &str, &HostRow)]) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut t = Table::new(
        dir,
        &[
            cols::Hosts::Node,
            cols::Hosts::Name,
            cols::Hosts::Role,
            cols::Hosts::Kind,
            cols::Hosts::Stack,
            cols::Hosts::LinkSpec,
            cols::Hosts::UpBps,
            cols::Hosts::DelayUs,
            cols::Hosts::QueueUs,
            cols::Hosts::ClockUs,
        ],
    )?;
    let opt = |v: Option<String>| v.unwrap_or_default();
    for &(h, name, r) in hosts {
        t.fields(&[
            h.to_string(),
            text(name),
            r.role.to_owned(),
            r.kind.to_owned(),
            text(&r.stack),
            opt(r.link_spec.as_deref().map(quoted)),
            opt(r.up_bps.map(|x| x.to_string())),
            opt(r.delay_us.map(|x| x.to_string())),
            opt(r.queue_us.map(|x| x.to_string())),
            r.clock_us.to_string(),
        ]);
    }
    t.finish()
}

/// [`NODE_COLS`] the nodes count: all but the network's last two.
fn node_cols() -> &'static [&'static str] {
    NODE_COLS.get(..NODE_COLS.len() - 2).unwrap_or_default()
}

/// The index of a [`NODE_BIN_COUNTERS`] counter.
fn nc(name: &str) -> usize {
    NODE_BIN_COUNTERS
        .iter()
        .position(|&n| n == name)
        .unwrap_or(0)
}

/// The index of an [`UP_COUNTERS`] counter.
fn uc(name: &str) -> usize {
    UP_COUNTERS.iter().position(|&n| n == name).unwrap_or(0)
}

/// [`WAIT_COLS`]' values for the waits `w`: their percentiles as the lab
/// reads a [`WaitHistogram`] ([`sketch::wait_percentile`]).
fn wait_cols(w: &[WaitHistogram; 2]) -> [Option<i64>; WAIT_COLS.len()] {
    let p = |h: &WaitHistogram, p: u32| sketch::wait_percentile(h, p).map(|d| d.as_millis());
    [
        Some(w[0].count() as i64),
        p(&w[0], 50),
        p(&w[0], 99),
        Some(w[1].count() as i64),
        p(&w[1], 50),
        p(&w[1], 99),
    ]
}

/// A node's readings at the two edges of a bin, from one incarnation.
struct Span<'a> {
    a: &'a NodeBinRecord,
    b: &'a NodeBinRecord,
}

impl Span<'_> {
    /// Counter `f` added in the bin; `None` where an edge lacks it (the
    /// legacy controller's, under another).
    fn delta(&self, f: usize) -> Option<i64> {
        let at = |r: &NodeBinRecord| r.counters.get(f).copied().unwrap_or(Some(0));
        Some(at(self.b)?.saturating_sub(at(self.a)?) as i64)
    }

    /// Counter `f` at the bin's end; `None` where it lacks it.
    fn gauge(&self, f: usize) -> Option<i64> {
        Some(self.b.counters.get(f).copied().unwrap_or(Some(0))? as i64)
    }

    /// Its waits' histograms in the bin; `None` where an edge lacks them.
    fn waits(&self) -> Option<[WaitHistogram; 2]> {
        let (b, a) = (self.b.waits.as_ref()?, self.a.waits.as_ref()?);
        let mut w = [WaitHistogram::default(); 2];
        for (x, (p, q)) in w.iter_mut().zip(b.iter().zip(a)) {
            for (y, (m, n)) in x.buckets.iter_mut().zip(p.buckets.iter().zip(&q.buckets)) {
                *y = m.saturating_sub(*n);
            }
        }
        Some(w)
    }
}

/// Every host's node bins by edge.
struct NodeBins<'a>(Vec<BTreeMap<u64, &'a NodeBinRecord>>);

impl NodeBins<'_> {
    /// Host `h`'s readings at bin `k`'s edges, if one incarnation took both.
    fn span(&self, h: HostIx, k: u64) -> Option<Span<'_>> {
        let m = self.0.get(h)?;
        let (a, b) = (*m.get(&k)?, *m.get(&(k + 1))?);
        (a.incarnation == b.incarnation).then_some(Span { a, b })
    }

    fn edges(&self) -> u64 {
        self.0
            .iter()
            .filter_map(|m| m.keys().next_back())
            .max()
            .map_or(0, |&k| k + 1)
    }
}

impl Report {
    /// Host `h`'s network counter `f` added in bin `k`; `None` outside WAN
    /// mode, and for a counter its network didn't measure
    /// ([`Report::wire_unmeasured`]).
    pub(crate) fn wire_delta(&self, h: HostIx, k: usize, f: usize) -> Option<i64> {
        if self.wire_unmeasured.contains(&f)
            || self.wire_ends.get(&(h, f)).is_some_and(|&end| k + 1 > end)
        {
            return None;
        }
        let (a, b) = (
            self.wire_bins.get(k)?.get(h)?,
            self.wire_bins.get(k + 1)?.get(h)?,
        );
        Some(b.get(f)?.saturating_sub(*a.get(f)?) as i64)
    }

    /// Writes the run's tables for its first swarm into `dir` (see the
    /// [module docs](self)); `bin` is [`crate::Scenario::wire_bins`]'s
    /// width, and `nodes` writes the `node_bins` table. Without transfer
    /// samples there are no `seconds` or `viewer_seconds`.
    pub fn write_tables(&self, dir: &Path, bin: Duration, nodes: bool) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let swarm = 0;
        let Some(spec) = self.scenario.swarms.get(swarm) else {
            return Ok(());
        };
        let start = spec.start;
        let viewers: Vec<_> = self.viewers.iter().filter(|v| v.swarm == swarm).collect();
        let series = self.series_data(swarm);
        if let Some(s) = &series {
            let mut cols = vec![cols::Seconds::Sec];
            cols.extend(s.cols.iter().map(|(n, _)| *n));
            let mut t = Table::new(dir, &cols)?;
            let mut row = Vec::with_capacity(cols.len());
            for k in 0..s.len() {
                row.clear();
                row.push(Some(k as i64));
                row.extend(s.cols.iter().map(|(n, v)| {
                    let x = v.get(k).copied().unwrap_or(-1);
                    // A budget not measured yet: no reading of it.
                    (*n != cols::Seconds::BudgetCapacity || x != 0).then_some(x)
                }));
                t.opt_ints(&row);
            }
            t.finish()?;
            let mut t = Table::new(
                dir,
                &[
                    cols::ViewerSeconds::Viewer,
                    cols::ViewerSeconds::Sec,
                    cols::ViewerSeconds::LagMs,
                    cols::ViewerSeconds::Frames,
                ],
            )?;
            for (i, (lag, frames)) in s.lag.iter().zip(&s.frames).enumerate() {
                for (k, (l, f)) in lag.iter().zip(frames).enumerate() {
                    // A second it wasn't there in (see `Report::series_data`).
                    if *f < 0 {
                        continue;
                    }
                    t.ints(&[i as i64, k as i64, *l, *f]);
                }
            }
            t.finish()?;
        }
        let ms_from = |at: Duration| ms_since(at, start);
        let mut t = Table::new(
            dir,
            &[
                cols::Reads::Viewer,
                cols::Reads::TMs,
                cols::Reads::Seq,
                cols::Reads::LagMs,
            ],
        )?;
        let mut stalls = Table::new(
            dir,
            &[
                cols::Stalls::Viewer,
                cols::Stalls::DelayMs,
                cols::Stalls::TMs,
                cols::Stalls::StallMs,
            ],
        )?;
        for (i, v) in viewers.iter().enumerate() {
            let reads = self.read_rows(v);
            for &(at, seq, lag) in &reads {
                t.ints(&[i as i64, at, seq as i64, lag]);
            }
            for d in DELAYS_MS {
                for (at, ms) in playout::play(&reads, d).stalls {
                    stalls.ints(&[i as i64, d, at, ms]);
                }
            }
        }
        t.finish()?;
        stalls.finish()?;
        let mut t = Table::new(
            dir,
            &[
                cols::Parents::TMs,
                cols::Parents::Node,
                cols::Parents::N,
                cols::Parents::Stream,
                cols::Parents::Parent,
                cols::Parents::Reason,
            ],
        )?;
        // Each node's changes so far: a pass's share its time, and
        // `parent_changes` keeps a node's in the order it made them.
        let mut made: BTreeMap<HostIx, u64> = BTreeMap::new();
        for p in &self.parent_changes {
            let n = made.entry(p.node).or_default();
            t.fields(&[
                ms_from(p.at).to_string(),
                p.node.to_string(),
                n.to_string(),
                p.stream.to_string(),
                p.parent.map_or(-1, |h| h as i64).to_string(),
                p.why.name().to_owned(),
            ]);
            *n += 1;
        }
        t.finish()?;
        if self.scenario.parent_checks {
            self.parent_checks_table(dir, start)?.finish()?;
        }
        let hostile = |h: HostIx| {
            matches!(
                self.scenario.hosts.get(h).map(|x| x.class),
                Some(HostClass::Hostile(_))
            )
        };
        let honest: Vec<HostIx> = viewers
            .iter()
            .map(|v| v.host)
            .filter(|&h| !hostile(h))
            .collect();
        let width = bin.max(Duration::from_millis(1));
        self.bins_table(dir, spec.seed, &honest, width)?.finish()?;
        let number: BTreeMap<HostIx, usize> = viewers
            .iter()
            .enumerate()
            .filter(|(_, v)| !hostile(v.host))
            .map(|(i, v)| (v.host, i))
            .collect();
        let mut hosts = vec![spec.seed];
        hosts.extend(viewers.iter().map(|v| v.host));
        if nodes {
            self.node_bins_table(dir, &hosts, &number, width)?
                .finish()?;
        }
        self.meter_samples_table(dir, &hosts, spec, start)?
            .finish()?;
        // Each node's channels, as its bins, with `nodes` alone: a sim
        // matrix's data stays as it was (it scales with nodes, peers and
        // seconds).
        if nodes && self.scenario.transfer_samples {
            self.peer_samples_table(dir, &hosts, start)?.finish()?;
        }
        if !self.sockets.is_empty() {
            self.sockets_table(dir, start)?.finish()?;
        }
        let rows = self.host_rows();
        let named: Vec<(HostIx, &str, &HostRow)> = rows
            .iter()
            .enumerate()
            .map(|(h, r)| {
                let name = self.scenario.hosts.get(h).map_or("", |x| x.name.as_str());
                (h, name, r)
            })
            .collect();
        write_hosts(dir, &named)?;
        let packets: Vec<(HostIx, &[PacketRecord])> = (0..self.scenario.hosts.len())
            .filter_map(|h| {
                let w = self.wan_host(h)?;
                (!w.packets.is_empty()).then_some((h, &w.packets[..]))
            })
            .collect();
        if !packets.is_empty() || self.scenario.packet_log.is_some() {
            write_packets(dir, start.into(), &packets)?;
        }
        if self.scenario.sctp_log.is_some() {
            let assocs: Vec<_> = (0..self.scenario.hosts.len())
                .filter_map(|h| Some((h, &self.wan_host(h)?.sctp)))
                .collect();
            write_sctp_events(dir, start.into(), &assocs)?;
        }
        if self.scenario.timer_log.is_some() {
            self.timers_table(dir, start)?.finish()?;
        }
        if self.scenario.link_log.is_some() {
            self.link_writes_table(dir, start)?.finish()?;
            self.link_reads_table(dir, start)?.finish()?;
            self.link_samples_table(dir, start)?.finish()?;
        }
        let mut t = Table::new(
            dir,
            &[
                cols::Viewers::Viewer,
                cols::Viewers::Host,
                cols::Viewers::Name,
                cols::Viewers::Up,
                cols::Viewers::Hostile,
                cols::Viewers::Churned,
                cols::Viewers::ClockMs,
                cols::Viewers::ArriveMs,
                cols::Viewers::DepartMs,
            ],
        )?;
        for (i, v) in viewers.iter().enumerate() {
            let h = self.hosts.get(v.host);
            let (arrive, _) = self.presence(v.host);
            let depart = self.departure(v.host);
            t.fields(&[
                i.to_string(),
                v.host.to_string(),
                text(&v.name),
                self.upload_cap(v.host).map_or(-1, |c| c as i64).to_string(),
                hostile(v.host).to_string(),
                h.is_some_and(|h| h.restarts > 0).to_string(),
                h.map_or(0, |h| h.clock_offset.as_millis()).to_string(),
                ms_from(arrive).to_string(),
                depart.map_or(String::new(), |(at, _)| ms_from(at).to_string()),
            ]);
        }
        t.finish()?;
        self.events_table(dir, &viewers, start)?.finish()?;
        if self.scenario.forecast_log {
            self.forecast_table(dir, &number, start)?.finish()?;
        }
        if self.scenario.forecast_log || self.scenario.request_logs {
            self.arrivals_table(dir, &number, start)?.finish()?;
        }
        if self.scenario.request_logs {
            self.haves_table(dir, start)?.finish()?;
            self.asks_table(dir, start)?.finish()?;
            let (decisions, sends) = self.seed_tables(dir, start)?;
            decisions.finish()?;
            sends.finish()?;
            self.path_probes_table(dir, start)?.finish()?;
        }
        let mut meta = JsonRow::default();
        meta.str(MetaText::Sim, self.sim);
        if let Some(sw) = self.scenario.swarms.first() {
            meta.int(MetaInt::Seed, sw.seed)
                .int(MetaInt::Streams, sw.options.stream_count.max(1));
        }
        if let Some(s) = &series {
            meta.int(MetaInt::Rate, s.rate)
                .int(MetaInt::Chunk, s.chunk)
                .int(MetaInt::Frame, s.frame)
                .int(MetaInt::Secs, s.secs)
                .json(MetaJson::SeedUp, format_args!("[{}]", s.seed_up.join(",")))
                .int(MetaInt::ViewerUp, s.viewer_up)
                .int(MetaInt::Seconds, s.len())
                .ints(MetaInts::Hostile, s.hostile.iter().copied());
        }
        let lost: u64 = self.hosts.iter().map(|h| h.forecasts_lost).sum();
        let parents_lost: u64 = self.hosts.iter().map(|h| h.parents_lost).sum();
        meta.int(MetaInt::Viewers, viewers.len())
            .int(MetaInt::BinMs, width.as_millis())
            .int(MetaInt::ForecastsLost, lost)
            .int(MetaInt::ParentsLost, parents_lost);
        if self.scenario.parent_checks {
            let lost: u64 = self.hosts.iter().map(|h| h.parent_checks_lost).sum();
            meta.int(MetaInt::ParentChecksLost, lost);
        }
        if self.scenario.decisions.is_some() {
            let lost: u64 = self.hosts.iter().map(|h| h.decisions_lost).sum();
            meta.int(MetaInt::DecisionsLost, lost);
        }
        if self.scenario.timer_log.is_some() {
            meta.int(
                MetaInt::TimersLost,
                self.hosts.iter().map(|h| h.timers_lost).sum::<u64>(),
            );
        }
        if self.scenario.link_log.is_some() {
            meta.int(
                MetaInt::LinkLogLost,
                self.hosts.iter().map(|h| h.link_log_lost).sum::<u64>(),
            );
        }
        if self.scenario.request_logs {
            let sum = |f: fn(&HostReport) -> u64| -> u64 { self.hosts.iter().map(f).sum() };
            meta.int(MetaInt::HeldLost, sum(|h| h.held_lost))
                .int(MetaInt::HavesLost, sum(|h| h.haves_lost))
                .int(MetaInt::AsksLost, sum(|h| h.requests_lost))
                .int(MetaInt::SeedLogLost, sum(|h| h.seed_log_lost));
        }
        let mut meta = meta.finish();
        meta.push('\n');
        std::fs::write(dir.join("series_meta.json"), meta)
    }

    /// The `parent_checks` table ([`Report::parent_checks`]), times in µs
    /// from `start`: a check's `chosen` its best candidate where it asked
    /// it (a graft, a switch).
    fn parent_checks_table(&self, dir: &Path, start: Duration) -> io::Result<Table> {
        let mut t = Table::new(
            dir,
            &[
                cols::ParentChecks::TUs,
                cols::ParentChecks::Node,
                cols::ParentChecks::Stream,
                cols::ParentChecks::Action,
                cols::ParentChecks::Chosen,
                cols::ParentChecks::BestPeer,
                cols::ParentChecks::BestLagUs,
                cols::ParentChecks::RunnerUpPeer,
                cols::ParentChecks::RunnerUpLagUs,
                cols::ParentChecks::Parent,
                cols::ParentChecks::ParentHaveUs,
                cols::ParentChecks::ParentPushUs,
                cols::ParentChecks::Unready,
                cols::ParentChecks::Subscriber,
                cols::ParentChecks::BackedOff,
                cols::ParentChecks::Stale,
                cols::ParentChecks::Behind,
                cols::ParentChecks::Votes,
            ],
        )?;
        let us = |at: Duration| -> i64 {
            match at.checked_sub(start) {
                Some(d) => d.as_micros() as i64,
                None => -(start.saturating_sub(at).as_micros() as i64),
            }
        };
        let host = |h: Option<HostIx>| h.map_or(String::new(), |h| h.to_string());
        let lag = |d: Option<strims_base::time::Duration>| {
            d.map_or(String::new(), |d| d.as_micros().to_string())
        };
        for c in &self.parent_checks {
            t.fields(&[
                us(c.at).to_string(),
                c.node.to_string(),
                c.stream.to_string(),
                c.action.name().to_owned(),
                host(c.best.filter(|_| c.action.asks())),
                host(c.best),
                lag(c.best_lag),
                host(c.runner_up),
                lag(c.runner_up_lag),
                host(c.parent),
                lag(c.parent_have),
                lag(c.parent_push),
                c.unready.to_string(),
                c.subscriber.to_string(),
                c.backed_off.to_string(),
                c.stale.to_string(),
                c.behind.to_string(),
                c.votes.to_string(),
            ]);
        }
        Ok(t)
    }

    /// Viewer `v`'s reads as the `reads` table has them: `(t_ms, seq,
    /// lag_ms)`, `t_ms` from its swarm's stream start.
    pub(crate) fn read_rows(&self, v: &ViewerReport) -> Vec<(i64, u64, i64)> {
        let start = self
            .scenario
            .swarms
            .get(v.swarm)
            .map_or(Duration::ZERO, |s| s.start);
        v.stats
            .lags
            .iter()
            .map(|&(seq, lag)| {
                let at = self.written_at(v.swarm, seq) + Duration::from_millis(u64::from(lag));
                (ms_since(at, start), seq, i64::from(lag))
            })
            .collect()
    }

    /// Every host's node bins, by edge.
    fn node_bins(&self) -> NodeBins<'_> {
        NodeBins(
            self.hosts
                .iter()
                .map(|h| h.node_bins.iter().map(|b| (b.bin, b)).collect())
                .collect(),
        )
    }

    /// The `bins` table ([`bin_cols`]), of `seed` and the `honest` viewers.
    fn bins_table(
        &self,
        dir: &Path,
        seed: HostIx,
        honest: &[HostIx],
        width: Duration,
    ) -> io::Result<Table> {
        let nb = self.node_bins();
        let edges = nb.edges().max(self.wire_bins.len() as u64);
        let mut t = Table::new(dir, &bin_cols())?;
        let w = width.as_millis() as i64;
        let start = self
            .scenario
            .swarms
            .first()
            .map_or(Duration::ZERO, |s| s.start);
        let wire_sum = |hosts: &[HostIx], k: usize, f: usize| -> Option<i64> {
            hosts.iter().map(|&h| self.wire_delta(h, k, f)).sum()
        };
        // Under another controller than the legacy one, a sum over no
        // viewer's readings is none.
        let legacy = self.legacy();
        for k in 0..edges.saturating_sub(1) {
            let spans: Vec<Span<'_>> = honest.iter().filter_map(|&h| nb.span(h, k)).collect();
            let read = legacy || !spans.is_empty();
            let sum = |f: usize| -> Option<i64> {
                read.then(|| spans.iter().map(|s| s.delta(f)).sum())
                    .flatten()
            };
            let mut parents: Vec<i64> = spans
                .iter()
                .filter_map(|s| s.gauge(nc("parents")))
                .collect();
            parents.sort_unstable();
            let s = nb.span(seed, k);
            let gauge = |f: usize| s.as_ref().and_then(|s| s.gauge(f));
            let delta = |f: usize| s.as_ref().and_then(|s| s.delta(f));
            let ku = k as usize;
            let avail = self
                .upload_cap_at(seed, start + width * (k as u32 + 1))
                .map(|c| c as i64);
            let mut row = vec![
                Some(k as i64),
                Some(k as i64 * w),
                Some(spans.len() as i64),
                sum(nc("hits")),
                sum(nc("misses")),
                sum(nc("pruned")),
                sketch::percentile(&parents, 50),
                sum(nc("ovh")),
                wire_sum(honest, ku, uc("up_bytes")),
                wire_sum(honest, ku, uc("up_packets")),
                wire_sum(honest, ku, uc("small_packets")),
                gauge(nc("capacity")),
                gauge(nc("busy")),
                avail,
                gauge(nc("copies")),
                delta(nc("sent")),
                delta(nc("pushed")),
                delta(nc("ovh")),
                self.wire_delta(seed, ku, uc("up_bytes")),
                self.wire_delta(seed, ku, uc("up_packets")),
                self.wire_delta(seed, ku, uc("small_packets")),
            ];
            // The node's counters of NODE_COLS, then the network's.
            let node_cols = node_cols();
            row.extend(node_cols.iter().map(|c| sum(nc(c))));
            row.push(wire_sum(honest, ku, uc("retransmits")));
            row.push(wire_sum(honest, ku, uc("drops")));
            let mut waits = read.then_some([WaitHistogram::default(); 2]);
            for sp in &spans {
                waits = waits.zip(sp.waits()).map(|(mut w, sw)| {
                    for (x, y) in w.iter_mut().zip(&sw) {
                        x.merge(y);
                    }
                    w
                });
            }
            row.extend(waits.map_or([None; WAIT_COLS.len()], |w| wait_cols(&w)));
            row.extend(node_cols.iter().map(|c| delta(nc(c))));
            row.push(self.wire_delta(seed, ku, uc("retransmits")));
            row.push(self.wire_delta(seed, ku, uc("drops")));
            match s.as_ref().and_then(Span::waits) {
                Some(w) => row.extend(wait_cols(&w)),
                None => row.extend([None; WAIT_COLS.len()]),
            }
            row.push(wire_sum(honest, ku, uc("window_cuts")));
            row.push(wire_sum(honest, ku, uc("rtos")));
            row.push(self.wire_delta(seed, ku, uc("window_cuts")));
            row.push(self.wire_delta(seed, ku, uc("rtos")));
            row.extend(ACK_COLS.iter().map(|c| wire_sum(honest, ku, uc(c))));
            row.extend(ACK_COLS.iter().map(|c| self.wire_delta(seed, ku, uc(c))));
            row.push(gauge(nc("budget_capacity")).filter(|&c| c > 0));
            let edge = start + width * (k as u32 + 1);
            let (ms, bytes) = self.up_queue_at(seed, edge);
            row.extend([ms, bytes]);
            t.opt_ints(&row);
        }
        Ok(t)
    }

    /// The `node_bins` table ([`node_bin_cols`]) of `hosts`, each with its
    /// viewer `number`.
    fn node_bins_table(
        &self,
        dir: &Path,
        hosts: &[HostIx],
        number: &BTreeMap<HostIx, usize>,
        width: Duration,
    ) -> io::Result<Table> {
        let nb = self.node_bins();
        let edges = nb.edges().max(self.wire_bins.len() as u64);
        let mut t = Table::new(dir, &node_bin_cols())?;
        let start = self
            .scenario
            .swarms
            .first()
            .map_or(Duration::ZERO, |s| s.start);
        let w = width.as_millis() as i64;
        let node_cols = node_cols();
        // Each host's offers by bin, where its offers were measured.
        let offered: BTreeMap<HostIx, Vec<[u64; 3]>> = hosts
            .iter()
            .filter_map(|&h| {
                let o = self.wan_host(h)?.offers.as_ref()?;
                Some((h, offer_bins(o, start.into(), width.into(), edges as usize)))
            })
            .collect();
        for k in 0..edges.saturating_sub(1) {
            let ku = k as usize;
            for &h in hosts {
                let Some(s) = nb.span(h, k) else {
                    continue;
                };
                let mut row = vec![
                    Some(k as i64),
                    Some(k as i64 * w),
                    Some(h as i64),
                    Some(number.get(&h).map_or(-1, |&i| i as i64)),
                    s.delta(nc("hits")),
                    s.delta(nc("misses")),
                    s.delta(nc("pruned")),
                    s.gauge(nc("parents")),
                    s.delta(nc("ovh")),
                    self.wire_delta(h, ku, uc("up_bytes")),
                    self.wire_delta(h, ku, uc("up_packets")),
                    self.wire_delta(h, ku, uc("small_packets")),
                ];
                row.extend(node_cols.iter().map(|c| s.delta(nc(c))));
                row.push(self.wire_delta(h, ku, uc("retransmits")));
                row.push(self.wire_delta(h, ku, uc("drops")));
                row.extend(s.waits().map_or([None; WAIT_COLS.len()], |w| wait_cols(&w)));
                row.push(self.wire_delta(h, ku, uc("window_cuts")));
                row.push(self.wire_delta(h, ku, uc("rtos")));
                row.extend(ACK_COLS.iter().map(|c| self.wire_delta(h, ku, uc(c))));
                let edge = start + width * (k as u32 + 1);
                let (ms, bytes) = self.up_queue_at(h, edge);
                row.extend([ms, bytes]);
                let o = offered.get(&h).and_then(|b| b.get(ku));
                row.extend(o.map_or([None; 3], |x| x.map(|v| Some(v as i64))));
                t.opt_ints(&row);
            }
        }
        Ok(t)
    }

    /// Host `h`'s access link, in WAN mode.
    fn wan_host(&self, h: HostIx) -> Option<&crate::report::WanHostReport> {
        let name = self.scenario.hosts.get(h).map(|x| x.name.as_str())?;
        self.wan.as_ref()?.hosts.iter().find(|w| w.name == name)
    }

    /// The `meter_samples` table: each host's meter samples from the first
    /// swarm's stream `start`, in order, its meter's capacity at each beside
    /// what it could upload then ([`Report::upload_cap_at`]), the readings
    /// and the truth the row's `meter_seed_p*` and `meter_{pop}_p*` take
    /// ([`Report::meter_series`]).
    ///
    /// The meter and its truth are a node's, one over all its swarms, so
    /// every host that took a sample has its rows, once: those of `first`,
    /// the first swarm's seed and viewers, then the other hosts' in host
    /// order. The columns of one swarm's state read `swarm`, the first, and
    /// are empty at a host that has none there.
    fn meter_samples_table(
        &self,
        dir: &Path,
        first: &[HostIx],
        swarm: &SwarmSpec,
        start: Duration,
    ) -> io::Result<Table> {
        let mut t = Table::new(
            dir,
            &[
                cols::MeterSamples::TMs,
                cols::MeterSamples::Node,
                cols::MeterSamples::Role,
                cols::MeterSamples::CapacityBps,
                cols::MeterSamples::AvailBps,
                cols::MeterSamples::RateBps,
                cols::MeterSamples::BusyPermille,
                cols::MeterSamples::QueueDelayMs,
                cols::MeterSamples::PathDelayMs,
                cols::MeterSamples::PathQueuedMs,
                cols::MeterSamples::PathLatestMs,
                cols::MeterSamples::Children,
                cols::MeterSamples::RequestsIn,
                cols::MeterSamples::Rejected,
                cols::MeterSamples::BytesWritten,
                cols::MeterSamples::ChannelBytes,
                cols::MeterSamples::BudgetCapacityBps,
                cols::MeterSamples::LatestFloorMs,
                cols::MeterSamples::Budget,
                cols::MeterSamples::Window,
                cols::MeterSamples::Copies,
                cols::MeterSamples::FirstWave,
                cols::MeterSamples::FirstWaveCapacityBps,
            ],
        )?;
        let others = (0..self.hosts.len()).filter(|h| !first.contains(h));
        for h in first.iter().copied().chain(others) {
            let Some(host) = self.hosts.get(h) else {
                continue;
            };
            let role = match self.scenario.hosts.get(h).map(|x| x.class) {
                _ if h == swarm.seed => "seed",
                Some(HostClass::Hostile(_)) => "hostile",
                _ if swarm.viewers.contains(&h) => "honest",
                _ => "",
            };
            // The seed's state changes of the first swarm, in time order.
            let changes: Vec<(Duration, SeedSample)> = host
                .runner
                .seed_changes
                .iter()
                .filter(|(_, s, _)| *s == 0)
                .map(|&(at, _, x)| (at, x))
                .collect();
            let opt = |v: Option<u64>| v.map_or(String::new(), |v| v.to_string());
            for m in host.runner.meter.iter().filter(|m| m.t >= start) {
                let i = changes.partition_point(|&(at, _)| at <= m.t);
                let seed = i
                    .checked_sub(1)
                    .and_then(|i| changes.get(i))
                    .map(|&(_, x)| x);
                let of_seed = |f: fn(&SeedSample) -> u64| opt(seed.as_ref().map(f));
                t.fields(&[
                    ms_since(m.t, start).to_string(),
                    h.to_string(),
                    role.to_owned(),
                    // Nothing sent yet: no reading.
                    Some(m.capacity)
                        .filter(|&c| c > 0)
                        .map_or(String::new(), |c| c.to_string()),
                    self.upload_cap_at(h, m.asked)
                        .map_or(String::new(), |c| c.to_string()),
                    m.rate.to_string(),
                    m.busy_permille.to_string(),
                    opt(m.queue_delay_ms.map(u64::from)),
                    opt(m.path_delay_ms.map(u64::from)),
                    opt(m.path_queued_ms.map(u64::from)),
                    opt(m.path_latest_ms.map(u64::from)),
                    opt(m.children.get(&0).map(|&c| c as u64)),
                    opt(m.requests_in.map(u64::from)),
                    opt(m.rejected.map(u64::from)),
                    m.bytes_written.to_string(),
                    opt(m.channel_bytes),
                    // Zero until measured: no reading.
                    opt(m.budget_capacity.get(&0).copied().filter(|&c| c > 0)),
                    opt(m.latest_floor_ms.get(&0).map(|&f| u64::from(f))),
                    // Zero until measured: no reading.
                    opt(seed.as_ref().map(|x| x.budget as u64).filter(|&b| b > 0)),
                    of_seed(|x| x.window as u64),
                    of_seed(|x| x.copies as u64),
                    of_seed(|x| x.first_wave as u64),
                    of_seed(|x| x.first_wave_capacity),
                ]);
            }
        }
        Ok(t)
    }

    /// Host `h`'s uplink queue at `at` (time since the start): its latest
    /// sample at or before it ([`WanHostReport::up_queue`], `up_backlog`),
    /// in ms and in bytes, each `None` outside WAN mode, before a sample or
    /// past `up_queue_until`.
    ///
    /// [`WanHostReport::up_queue`]: crate::report::WanHostReport::up_queue
    fn up_queue_at(&self, h: HostIx, at: Duration) -> (Option<i64>, Option<i64>) {
        let name = self.scenario.hosts.get(h).map(|x| x.name.as_str());
        let Some(w) = self
            .wan
            .as_ref()
            .and_then(|w| w.hosts.iter().find(|w| Some(w.name.as_str()) == name))
        else {
            return (None, None);
        };
        let at = strims_base::time::Duration::from(at);
        if w.up_queue_until.is_some_and(|u| at > u) {
            return (None, None);
        }
        let last = |i: usize| i.checked_sub(1);
        let wait = last(w.up_queue.partition_point(|&(t, _)| t <= at))
            .and_then(|i| w.up_queue.get(i))
            .map(|&(_, d)| d.as_millis().max(0));
        let bytes = last(w.up_backlog.partition_point(|&(t, _)| t <= at))
            .and_then(|i| w.up_backlog.get(i))
            .map(|&(_, b)| i64::try_from(b).unwrap_or(i64::MAX));
        (wait, bytes)
    }

    /// The `peer_samples` table of `hosts`: each one's channels of the
    /// first swarm at each of its transfer samples from the stream's
    /// `start` ([`HostReport::transfers`]' peers), a row a peer.
    fn peer_samples_table(
        &self,
        dir: &Path,
        hosts: &[HostIx],
        start: Duration,
    ) -> io::Result<Table> {
        let mut t = Table::new(dir, &PEER_SAMPLE_COLS)?;
        for &h in hosts {
            let Some(host) = self.hosts.get(h) else {
                continue;
            };
            for (at, _, x) in host
                .transfers
                .iter()
                .filter(|(at, s, _)| *s == 0 && *at >= start)
            {
                let at = ms_since(*at, start).to_string();
                let opt = |v: Option<String>| v.unwrap_or_default();
                for p in &x.peers {
                    t.fields(&[
                        at.clone(),
                        h.to_string(),
                        opt(p.peer.map(|p| p.to_string())),
                        p.sent.to_string(),
                        p.received.to_string(),
                        p.requests_in.to_string(),
                        p.requests_out.to_string(),
                        opt(p.queued.map(|q| q[0].to_string())),
                        opt(p.queued.map(|q| q[1].to_string())),
                        opt(p.cwnd.map(|x| x.to_string())),
                        opt(p.flight.map(|x| x.to_string())),
                        opt(p.rtt_ms.map(|x| x.to_string())),
                        opt(p.cto_ms.map(|x| x.to_string())),
                        opt(p.pending.map(|x| x.to_string())),
                    ]);
                }
            }
        }
        Ok(t)
    }

    /// The `sockets` table: a testbed run's TCP sockets
    /// ([`Report::sockets`]), times from `start`.
    fn sockets_table(&self, dir: &Path, start: Duration) -> io::Result<Table> {
        let mut t = Table::new(dir, &SOCKET_COLS)?;
        let opt = |v: Option<u64>| v.map_or(String::new(), |v| v.to_string());
        for x in &self.sockets {
            t.fields(&[
                ms_since(x.t, start).to_string(),
                x.node.to_string(),
                x.peer.map_or(String::new(), |p| p.to_string()),
                opt(x.rtt_us),
                opt(x.rttvar_us),
                opt(x.min_rtt_us),
                opt(x.cwnd_segments),
                opt(x.ssthresh_segments),
                opt(x.bytes_sent),
                opt(x.bytes_acked),
                opt(x.bytes_received),
                opt(x.notsent_bytes),
                opt(x.segs_out),
                opt(x.segs_in),
                opt(x.data_segs_out),
                opt(x.data_segs_in),
                opt(x.retrans_segments),
                opt(x.delivery_rate_bps),
                opt(x.pacing_rate_bps),
            ]);
        }
        Ok(t)
    }

    /// The `timers` table: every host's timers in the order its log kept
    /// them, host by host, each numbered from 0 in that order (`n`, its
    /// key with the node), times in µs from `start`.
    fn timers_table(&self, dir: &Path, start: Duration) -> io::Result<Table> {
        let mut t = Table::new(
            dir,
            &[
                cols::Timers::TUs,
                cols::Timers::Node,
                cols::Timers::N,
                cols::Timers::Source,
                cols::Timers::ArmedUs,
                cols::Timers::DeadlineUs,
                cols::Timers::LateUs,
                cols::Timers::RequestedUs,
                cols::Timers::Context,
                cols::Timers::Repoll,
            ],
        )?;
        let start = i64::try_from(start.as_micros()).unwrap_or(i64::MAX);
        for (h, host) in self.hosts.iter().enumerate() {
            let Some(context) = host.timer_context.map(|c| c.name()) else {
                continue;
            };
            for (n, r) in host.timers.iter().enumerate() {
                t.fields(&[
                    (r.fired_us - start).to_string(),
                    h.to_string(),
                    n.to_string(),
                    r.source.name().to_owned(),
                    (r.armed_us - start).to_string(),
                    (r.deadline_us - start).to_string(),
                    (r.fired_us - r.deadline_us).to_string(),
                    r.requested_us.to_string(),
                    context.to_owned(),
                    r.repoll.map_or_else(String::new, |x| x.to_string()),
                ]);
            }
        }
        Ok(t)
    }

    /// The `path_probes` table: every host's probes, host by host, each
    /// host's in the order they were sent (then by peer), times in µs from
    /// `start`.
    fn path_probes_table(&self, dir: &Path, start: Duration) -> io::Result<Table> {
        let mut t = Table::new(
            dir,
            &[
                cols::PathProbes::SentUs,
                cols::PathProbes::Node,
                cols::PathProbes::Peer,
                cols::PathProbes::Written,
                cols::PathProbes::Rode,
                cols::PathProbes::AckedUs,
                cols::PathProbes::ReadingBps,
                cols::PathProbes::SpanUs,
            ],
        )?;
        let start = i64::try_from(start.as_micros()).unwrap_or(i64::MAX);
        let opt = |x: Option<i64>| x.map_or(String::new(), |x| x.to_string());
        for (h, host) in self.hosts.iter().enumerate() {
            let mut probes = host.path_probes.clone();
            probes.sort_by_key(|p| (p.sent_us, p.peer));
            for p in probes {
                t.fields(&[
                    (p.sent_us - start).to_string(),
                    h.to_string(),
                    p.peer.map_or(String::new(), |x| x.to_string()),
                    p.written.to_string(),
                    p.ride.name().to_owned(),
                    opt(p.acked_us.map(|x| x - start)),
                    p.rate.map_or(String::new(), |x| x.to_string()),
                    opt(p.span_us),
                ]);
            }
        }
        Ok(t)
    }

    /// The `link_writes` table: every host's links' writes in the order
    /// its log made them, host by host, times in µs from `start`.
    fn link_writes_table(&self, dir: &Path, start: Duration) -> io::Result<Table> {
        let mut t = Table::new(
            dir,
            &[
                cols::LinkWrites::TUs,
                cols::LinkWrites::Node,
                cols::LinkWrites::Peer,
                cols::LinkWrites::Link,
                cols::LinkWrites::Kind,
                cols::LinkWrites::Off,
                cols::LinkWrites::N,
                cols::LinkWrites::Bytes,
                cols::LinkWrites::QueuedUs,
                cols::LinkWrites::DoneUs,
                cols::LinkWrites::UnsentBefore,
                cols::LinkWrites::Wait,
                cols::LinkWrites::RecKind,
                cols::LinkWrites::Seq,
            ],
        )?;
        let start = i64::try_from(start.as_micros()).unwrap_or(i64::MAX);
        for (h, host) in self.hosts.iter().enumerate() {
            let rows = &host.link_rows;
            let us = |t| rows.us(t) - start;
            for (k, w) in &rows.writes {
                t.fields(&[
                    us(w.began).to_string(),
                    h.to_string(),
                    k.peer.to_string(),
                    k.link.to_string(),
                    link_kind(k.kind).to_owned(),
                    w.off.to_string(),
                    w.n.to_string(),
                    w.bytes.to_string(),
                    w.queued.map_or(String::new(), |q| us(q).to_string()),
                    us(w.done).to_string(),
                    w.unsent_before.map_or(String::new(), |b| b.to_string()),
                    w.wait.map_or("none", |w| w.name()).to_owned(),
                    String::new(),
                    String::new(),
                ]);
            }
        }
        Ok(t)
    }

    /// The `link_reads` table: every host's links' reads in the order its
    /// log made them, host by host, times in µs from `start`.
    fn link_reads_table(&self, dir: &Path, start: Duration) -> io::Result<Table> {
        let mut t = Table::new(
            dir,
            &[
                cols::LinkReads::TUs,
                cols::LinkReads::Node,
                cols::LinkReads::Peer,
                cols::LinkReads::Link,
                cols::LinkReads::Kind,
                cols::LinkReads::Off,
                cols::LinkReads::N,
                cols::LinkReads::Bytes,
                cols::LinkReads::TakenUs,
                cols::LinkReads::RecKind,
                cols::LinkReads::Seq,
            ],
        )?;
        let start = i64::try_from(start.as_micros()).unwrap_or(i64::MAX);
        for (h, host) in self.hosts.iter().enumerate() {
            let rows = &host.link_rows;
            let us = |t| rows.us(t) - start;
            for (k, r) in &rows.reads {
                t.fields(&[
                    us(r.at).to_string(),
                    h.to_string(),
                    k.peer.to_string(),
                    k.link.to_string(),
                    link_kind(k.kind).to_owned(),
                    r.off.to_string(),
                    r.n.to_string(),
                    r.bytes.to_string(),
                    r.taken.map_or(String::new(), |q| us(q).to_string()),
                    String::new(),
                    String::new(),
                ]);
            }
        }
        Ok(t)
    }

    /// The `link_samples` table: every host's links' readings in the order
    /// its log made them, host by host, times in µs from `start`; of the
    /// readings of one key at one µs, the last.
    fn link_samples_table(&self, dir: &Path, start: Duration) -> io::Result<Table> {
        let mut t = Table::new(
            dir,
            &[
                cols::LinkSamples::TUs,
                cols::LinkSamples::Node,
                cols::LinkSamples::Peer,
                cols::LinkSamples::Link,
                cols::LinkSamples::Source,
                cols::LinkSamples::Cause,
                cols::LinkSamples::UnsentBytes,
                cols::LinkSamples::UnackedBytes,
                cols::LinkSamples::CwndBytes,
                cols::LinkSamples::SsthreshBytes,
                cols::LinkSamples::SrttUs,
                cols::LinkSamples::RttvarUs,
                cols::LinkSamples::RetransSegments,
                cols::LinkSamples::DeliveryRateBps,
                cols::LinkSamples::BufferedBytes,
                cols::LinkSamples::LowatBytes,
                cols::LinkSamples::UplinkQueueUs,
                cols::LinkSamples::LinkPendingBytes,
                cols::LinkSamples::WriteHeld,
                cols::LinkSamples::QosBacklogBytes,
            ],
        )?;
        let start = i64::try_from(start.as_micros()).unwrap_or(i64::MAX);
        for (h, host) in self.hosts.iter().enumerate() {
            let rows = &host.link_rows;
            let us = |t| rows.us(t) - start;
            // The last reading of each key at its µs.
            let mut seen = std::collections::BTreeSet::new();
            let mut last: Vec<_> = rows
                .samples
                .iter()
                .rev()
                .filter(|(k, s)| seen.insert((*k, us(s.at), s.source, s.cause)))
                .collect();
            last.reverse();
            for (k, s) in last {
                let mut fields = vec![
                    us(s.at).to_string(),
                    h.to_string(),
                    k.peer.to_string(),
                    k.link.to_string(),
                    s.source.name().to_owned(),
                    s.cause.name().to_owned(),
                ];
                fields.extend(
                    s.readings()
                        .map(|v| v.map_or(String::new(), |v| v.to_string())),
                );
                t.fields(&fields);
            }
        }
        Ok(t)
    }

    /// The `events` table (see the [module docs](self)), times from
    /// `start`.
    fn events_table(
        &self,
        dir: &Path,
        viewers: &[&ViewerReport],
        start: Duration,
    ) -> io::Result<Table> {
        let mut t = Table::new(
            dir,
            &[
                cols::Events::TUs,
                cols::Events::Kind,
                cols::Events::Node,
                cols::Events::Peer,
                cols::Events::Value,
                cols::Events::Detail,
            ],
        )?;
        let us = |at: Duration| -> i64 {
            match at.checked_sub(start) {
                Some(d) => d.as_micros() as i64,
                None => -(start.saturating_sub(at).as_micros() as i64),
            }
        };
        let mut rows: Vec<(i64, Kind, i64, i64, i64, String)> = Vec::new();
        let mut push =
            |at: Duration, kind: Kind, node: i64, peer: i64, value: i64, detail: &str| {
                rows.push((us(at), kind, node, peer, value, text(detail)));
            };
        let first = |g: &[HostIx]| g.first().map_or(-1, |&h| h as i64);
        let groups = |a: &[HostIx], b: &[HostIx]| (a.len() * b.len()) as i64;
        // The faults the run applied (a skipped one is only the trace's).
        for f in self.applied_faults() {
            let at = f.at;
            match &f.fault {
                Fault::Partition(a, b) => {
                    push(at, Kind::Partition, first(a), first(b), groups(a, b), "")
                }
                Fault::Repair(a, b) => push(at, Kind::Repair, first(a), first(b), groups(a, b), ""),
                Fault::Hold(a, b) => push(at, Kind::Hold, first(a), first(b), groups(a, b), ""),
                Fault::Release(a, b) => {
                    push(at, Kind::Release, first(a), first(b), groups(a, b), "")
                }
                Fault::Crash(h) => push(at, Kind::Crash, *h as i64, -1, 0, ""),
                Fault::Restart(h) => push(at, Kind::Restart, *h as i64, -1, 0, ""),
                Fault::Latency(a, b, d) => push(
                    at,
                    Kind::Latency,
                    first(a),
                    first(b),
                    d.as_millis() as i64,
                    "both",
                ),
                Fault::LatencyFrom(a, b, d) => push(
                    at,
                    Kind::Latency,
                    first(a),
                    first(b),
                    d.as_millis() as i64,
                    "one-way",
                ),
                Fault::PauseReading(h) => push(at, Kind::PauseReading, *h as i64, -1, 0, ""),
                Fault::ResumeReading(h) => push(at, Kind::ResumeReading, *h as i64, -1, 0, ""),
                Fault::ResetWriter(s) => push(at, Kind::ResetWriter, *s as i64, -1, 0, ""),
                Fault::Uplink(h, bps) => push(at, Kind::RateLimit, *h as i64, -1, *bps as i64, ""),
                Fault::Connect { from, to, network } => push(
                    at,
                    Kind::Connect,
                    *from as i64,
                    *to as i64,
                    *network as i64,
                    "",
                ),
                Fault::Depart(h, how) => {
                    let (value, detail) = match how {
                        Departure::Graceful => (0, "graceful"),
                        Departure::Abrupt => (1, "abrupt"),
                    };
                    push(at, Kind::Depart, *h as i64, -1, value, detail)
                }
            }
        }
        for (h, spec) in self.scenario.hosts.iter().enumerate() {
            if let Some(at) = spec.arrive_at {
                push(at, Kind::Arrive, h as i64, -1, 0, "");
            }
        }
        // A parent's loss at its departure (the `depart` event's time and
        // how, as the `viewers` table's `depart_ms`), then the viewer's
        // notice, if it came, never before the departure
        // (`World::parent_gone`).
        for l in &self.parent_losses {
            let (at, how) = match self.departure(l.parent) {
                Some((at, Departure::Graceful)) => (at, "graceful"),
                Some((at, Departure::Abrupt)) => (at, "abrupt"),
                None => (Duration::from_millis(l.departed_ms), ""),
            };
            push(
                at,
                Kind::ParentDeparted,
                l.viewer as i64,
                l.parent as i64,
                l.streams as i64,
                how,
            );
            if let Some(n) = l.noticed_ms {
                debug_assert!(n >= l.departed_ms, "a notice before its departure: {l:?}");
                push(
                    Duration::from_millis(n),
                    Kind::ParentNoticed,
                    l.viewer as i64,
                    l.parent as i64,
                    n as i64 - l.departed_ms as i64,
                    "",
                );
            }
        }
        // The uplinks' rates and the software caps as levels, from the
        // run's start: each site's rate for the first swarm's seed and for
        // every host that steps, then its steps; the starting cap of each
        // host a fault caps (the faults are its steps).
        let seed = self.scenario.swarms.first().map(|s| s.seed);
        let capped: BTreeSet<HostIx> = self
            .applied_faults()
            .filter_map(|f| match f.fault {
                Fault::Uplink(h, _) => Some(h),
                _ => None,
            })
            .collect();
        for (h, spec) in self.scenario.hosts.iter().enumerate() {
            if let Some(cap) = spec.uplink.filter(|_| capped.contains(&h)) {
                push(
                    Duration::ZERO,
                    Kind::RateLimit,
                    h as i64,
                    -1,
                    cap as i64,
                    "",
                );
            }
            if let Some(site) = spec.site
                && (seed == Some(h) || !spec.up_steps.is_empty())
            {
                push(
                    Duration::ZERO,
                    Kind::UplinkRate,
                    h as i64,
                    -1,
                    site.profile.up as i64,
                    "",
                );
            }
            for &(at, bps) in &spec.up_steps {
                push(at, Kind::UplinkRate, h as i64, -1, bps as i64, "");
            }
            for c in &spec.competing {
                push(
                    c.start,
                    Kind::CompetingStart,
                    h as i64,
                    -1,
                    c.rtt.as_millis() as i64,
                    "",
                );
                push(c.stop, Kind::CompetingStop, h as i64, -1, 0, "");
            }
        }
        for v in viewers {
            for j in &v.stats.joins {
                let at = Duration::from_millis(j.start_ms);
                push(at, Kind::Join, v.host as i64, -1, 0, "");
                if let Some(ms) = j.first_frame_ms {
                    let d = ms.saturating_sub(j.start_ms) as i64;
                    push(
                        Duration::from_millis(ms),
                        Kind::FirstRead,
                        v.host as i64,
                        -1,
                        d,
                        "",
                    );
                }
                if let Some(ms) = j.caught_up_ms {
                    let d = ms.saturating_sub(j.start_ms) as i64;
                    push(
                        Duration::from_millis(ms),
                        Kind::CaughtUp,
                        v.host as i64,
                        -1,
                        d,
                        "",
                    );
                }
            }
        }
        if let Some(seed) = self.scenario.swarms.first().map(|s| s.seed)
            && let Some(h) = self.hosts.get(seed)
        {
            for &(at, s, sample) in &h.runner.seed_changes {
                if s == 0 {
                    push(at, Kind::Copies, seed as i64, -1, sample.copies as i64, "");
                }
            }
        }
        rows.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.name().cmp(b.1.name()))
                .then(a.2.cmp(&b.2))
        });
        for (at, kind, node, peer, value, detail) in rows {
            t.fields(&[
                at.to_string(),
                kind.name().to_owned(),
                node.to_string(),
                peer.to_string(),
                value.to_string(),
                detail,
            ]);
        }
        Ok(t)
    }

    /// The `forecast` table (see the [module docs](self)): every host's
    /// forecast log, `number` the viewers' numbers, times from `start`.
    fn forecast_table(
        &self,
        dir: &Path,
        number: &BTreeMap<HostIx, usize>,
        start: Duration,
    ) -> io::Result<Table> {
        let mut t = Table::new(
            dir,
            &[
                cols::Forecast::TMs,
                cols::Forecast::Node,
                cols::Forecast::Viewer,
                cols::Forecast::Peer,
                cols::Forecast::PeerHonest,
                cols::Forecast::Stream,
                cols::Forecast::Seq,
                cols::Forecast::SampleMs,
                cols::Forecast::MeanMs,
                cols::Forecast::HorizonMs,
                cols::Forecast::Samples,
                cols::Forecast::Fresh,
                cols::Forecast::Lazy,
                cols::Forecast::FirstSight,
                cols::Forecast::Run,
                cols::Forecast::SeenMs,
                cols::Forecast::HeldMs,
                cols::Forecast::ChannelOpenMs,
                cols::Forecast::Live,
            ],
        )?;
        let ms = |at: Duration| -> i64 {
            match at.checked_sub(start) {
                Some(d) => d.as_millis() as i64,
                None => -(start.saturating_sub(at).as_millis() as i64),
            }
        };
        let starts = incarnations(self);
        let place = |h: HostIx, at: Duration| -> Duration {
            starts
                .get(h)
                .and_then(|s| s.iter().rev().find(|&&t| t <= at).copied())
                .unwrap_or(Duration::ZERO)
        };
        // ... and when the one after it did, if any.
        let next = |h: HostIx, at: Duration| -> Duration {
            starts
                .get(h)
                .and_then(|s| s.iter().find(|&&t| t > at).copied())
                .unwrap_or(Duration::MAX)
        };
        // Every host's chunks by index, with when each incarnation first
        // held it, in order.
        let held: Vec<BTreeMap<u64, Vec<Duration>>> = self
            .hosts
            .iter()
            .map(|h| {
                let mut m: BTreeMap<u64, Vec<Duration>> = BTreeMap::new();
                for &(seq, at) in &h.held {
                    m.entry(seq).or_default().push(at);
                }
                for v in m.values_mut() {
                    v.sort_unstable();
                }
                m
            })
            .collect();
        for (h, host) in self.hosts.iter().enumerate() {
            for r in &host.forecasts {
                let f = &r.forecast;
                let seen = r.at.saturating_sub(f.sample.to_std().unwrap_or_default());
                let est = f.estimate;
                // The peer's first hold in the incarnation that announced
                // it, and whether it came after we took our place too.
                let truth = r.peer.and_then(|p| {
                    let (since, until) = (place(p, r.at), next(p, r.at));
                    held.get(p)?
                        .get(&f.bin.base_offset())?
                        .iter()
                        .find(|&&t| t >= since && t < until)
                        .copied()
                });
                let opened = r.opened;
                let live = truth.is_some_and(|t| t >= place(h, r.at) && t >= opened);
                t.fields(&[
                    ms(r.at).to_string(),
                    h.to_string(),
                    number.get(&h).map_or(-1, |&i| i as i64).to_string(),
                    r.peer.map_or(-1, |p| p as i64).to_string(),
                    r.peer
                        .is_some_and(|p| {
                            !matches!(
                                self.scenario.hosts.get(p).map(|x| x.class),
                                Some(HostClass::Hostile(_))
                            )
                        })
                        .to_string(),
                    f.stream.to_string(),
                    f.bin.base_offset().to_string(),
                    f.sample.as_millis().to_string(),
                    est.map_or(-1, |e| e.mean.as_millis()).to_string(),
                    est.map_or(-1, |e| e.horizon.as_millis()).to_string(),
                    est.map_or(0, |e| e.samples).to_string(),
                    est.is_some_and(|e| e.fresh).to_string(),
                    f.lazy.to_string(),
                    f.first_sight.to_string(),
                    f.run.to_string(),
                    ms(seen).to_string(),
                    truth.map_or(String::new(), |t| ms(t).to_string()),
                    ms(opened).to_string(),
                    live.to_string(),
                ]);
            }
        }
        Ok(t)
    }

    /// The `arrivals` table (see the [module docs](self)): every chunk
    /// each host first held, with its timeline there.
    fn arrivals_table(
        &self,
        dir: &Path,
        number: &BTreeMap<HostIx, usize>,
        start: Duration,
    ) -> io::Result<Table> {
        let ms = |at: Duration| ms_from(start, at);
        let opt = |x: Option<Duration>| x.map_or(String::new(), |x| ms(x).to_string());
        let hostn = |x: Option<HostIx>| x.map_or(-1, |h| h as i64).to_string();
        let mut t = Table::new(
            dir,
            &[
                cols::Arrivals::TMs,
                cols::Arrivals::Node,
                cols::Arrivals::Viewer,
                cols::Arrivals::Seq,
                cols::Arrivals::How,
                cols::Arrivals::Peer,
                cols::Arrivals::Parent,
                cols::Arrivals::ExpectedMs,
                cols::Arrivals::ReleasedMs,
                cols::Arrivals::AskedMs,
                cols::Arrivals::Asks,
                cols::Arrivals::LastAskPeer,
                cols::Arrivals::LastAskMs,
                cols::Arrivals::RttMs,
                cols::Arrivals::Incarnation,
            ],
        )?;
        let starts = incarnations(self);
        for (h, r) in self.hosts.iter().enumerate() {
            let viewer = number.get(&h).map_or(-1, |&i| i as i64).to_string();
            for a in &r.arrivals {
                t.fields(&[
                    ms(a.at).to_string(),
                    h.to_string(),
                    viewer.clone(),
                    a.held.bin.base_offset().to_string(),
                    a.held.how.name().to_string(),
                    hostn(a.peer),
                    hostn(a.parent),
                    opt(a.expected),
                    opt(a.released),
                    opt(a.asked),
                    a.held.asks.to_string(),
                    hostn(a.asked_peer),
                    opt(a.last_ask),
                    a.held.rtt.as_millis().to_string(),
                    incarnation(&starts, h, a.at).to_string(),
                ]);
            }
        }
        Ok(t)
    }

    /// Whether host `h` is honest: not a hostile host.
    fn honest(&self, h: HostIx) -> bool {
        !matches!(
            self.scenario.hosts.get(h).map(|x| x.class),
            Some(HostClass::Hostile(_))
        )
    }

    /// The `seed_decisions` and `seed_sends` tables (see the [module
    /// docs](self)): every host's seed log, times from `start`, each peer's
    /// incarnation at the record as `asks`' `peer_incarnation`, each record
    /// numbered by its place in its seed's log (the order taken), every
    /// column as `strims_ppspp`'s seed log writes it.
    fn seed_tables(&self, dir: &Path, start: Duration) -> io::Result<(Table, Table)> {
        use strims_ppspp::swarm_controller::legacy::scheduler_peer::seed_log::{
            RowHead, decision_fields, send_fields,
        };
        let starts = incarnations(self);
        let mut t = Table::new(dir, &cols::SeedDecisions::all())?;
        let mut sends = Table::new(dir, &cols::SeedSends::all())?;
        // A row's time, the seed's host, its place in the seed's log, and
        // the peer's host with its incarnation at `then`.
        let head =
            |at: Duration, h: HostIx, n: usize, peer: Option<HostIx>, then: Duration| RowHead {
                t_ms: ms_since(at, start),
                node: h as u64,
                n: n as u64,
                peer: peer.map(|p| p as u64),
                peer_incarnation: peer.map(|p| incarnation(&starts, p, then) as u64),
            };
        for (h, host) in self.hosts.iter().enumerate() {
            for (n, x) in host.seed_decisions.iter().enumerate() {
                let ms = |t| ms_since(x.true_time(t), start);
                t.fields(&decision_fields(
                    &head(x.at, h, n, x.peer, x.at),
                    &x.record,
                    &ms,
                ));
            }
            for (n, x) in host.seed_sends.iter().enumerate() {
                let ms = |t| ms_since(x.true_time(t), start);
                let row = send_fields(&head(x.ended, h, n, x.peer, x.queued), &x.record, &ms);
                sends.fields(&row);
            }
        }
        Ok((t, sends))
    }

    /// The `haves` table (see the [module docs](self)): every chunk a HAVE
    /// first announced to each host on each channel, times from `start`.
    fn haves_table(&self, dir: &Path, start: Duration) -> io::Result<Table> {
        let ms = |at: Duration| ms_from(start, at);
        let mut t = Table::new(
            dir,
            &[
                cols::Haves::TMs,
                cols::Haves::Node,
                cols::Haves::Honest,
                cols::Haves::Peer,
                cols::Haves::PeerHonest,
                cols::Haves::Stream,
                cols::Haves::Seq,
                cols::Haves::ChannelOpenMs,
                cols::Haves::PeerIncarnation,
            ],
        )?;
        let starts = incarnations(self);
        for (h, r) in self.hosts.iter().enumerate() {
            let honest = self.honest(h).to_string();
            for x in &r.haves {
                t.fields(&[
                    ms(x.at).to_string(),
                    h.to_string(),
                    honest.clone(),
                    x.peer.map_or(-1, |p| p as i64).to_string(),
                    x.peer.is_some_and(|p| self.honest(p)).to_string(),
                    x.have.stream.to_string(),
                    x.have.bin.base_offset().to_string(),
                    ms(x.opened).to_string(),
                    x.peer
                        .map_or(String::new(), |p| incarnation(&starts, p, x.at).to_string()),
                ]);
            }
        }
        Ok(t)
    }

    /// The `asks` table (see the [module docs](self)): every request each
    /// host's request round made, the asked peer's row and then one per
    /// rival, times from `start`.
    fn asks_table(&self, dir: &Path, start: Duration) -> io::Result<Table> {
        let ms = |at: Duration| ms_from(start, at);
        let mut t = Table::new(dir, &ASK_COLS)?;
        let starts = incarnations(self);
        let mut ask = 0u64;
        for (h, r) in self.hosts.iter().enumerate() {
            let honest = self.honest(h).to_string();
            for x in &r.requests {
                let tt = |at: strims_base::time::Time| (at - x.epoch).to_std().unwrap_or_default();
                let rec = &x.record;
                let at = tt(rec.at);
                let since = starts
                    .get(h)
                    .and_then(|s| s.get(incarnation(&starts, h, at)))
                    .copied()
                    .unwrap_or_default();
                let opt = |v: Option<strims_base::time::Time>| {
                    v.map_or(String::new(), |v| ms(tt(v)).to_string())
                };
                let rows = std::iter::once((x.peer, &rec.asked, true)).chain(
                    x.rivals
                        .iter()
                        .zip(&rec.rivals)
                        .map(|(&p, w)| (p, w, false)),
                );
                for (peer, w, picked) in rows {
                    let only = |v: String| if picked { v } else { String::new() };
                    t.fields(&[
                        ms(at).to_string(),
                        h.to_string(),
                        honest.clone(),
                        ask.to_string(),
                        "flight".to_owned(),
                        peer.map_or(-1, |p| p as i64).to_string(),
                        peer.is_some_and(|p| self.honest(p)).to_string(),
                        picked.to_string(),
                        w.announced.is_some().to_string(),
                        rec.stream.to_string(),
                        rec.bin.base_offset().to_string(),
                        only(rec.timeout.as_millis().to_string()),
                        w.rtt.as_millis().to_string(),
                        opt(w.predicted.map(|p| p.0)),
                        String::new(),
                        String::new(),
                        opt(w.predicted.map(|p| p.1)),
                        opt(w.announced),
                        opt(rec.released),
                        only(rec.end.name().to_owned()),
                        only(rec.end.reason().to_owned()),
                        only(ms(tt(rec.ended)).to_string()),
                        ms(tt(w.channel_open)).to_string(),
                        ms(since).to_string(),
                        peer.map_or(String::new(), |p| incarnation(&starts, p, at).to_string()),
                    ]);
                }
                ask += 1;
            }
        }
        Ok(t)
    }
}

/// The ms from `start` to `at`, negative before it.
fn ms_from(start: Duration, at: Duration) -> i64 {
    match at.checked_sub(start) {
        Some(d) => d.as_millis() as i64,
        None => -(start.saturating_sub(at).as_millis() as i64),
    }
}

/// When each host's incarnations started, in order, the run's start the
/// first's (its applied restarts): a chunk an earlier one held isn't what
/// a later one announced.
fn incarnations(r: &Report) -> Vec<Vec<Duration>> {
    let mut starts: Vec<Vec<Duration>> = vec![vec![Duration::ZERO]; r.scenario.hosts.len()];
    for f in r.applied_faults() {
        if let Fault::Restart(h) = f.fault
            && let Some(s) = starts.get_mut(h)
        {
            s.push(f.at);
        }
    }
    for s in &mut starts {
        s.sort_unstable();
    }
    starts
}

/// Host `h`'s incarnation at `at` (`starts` [`incarnations`]): its
/// restarts by then, the first 0.
fn incarnation(starts: &[Vec<Duration>], h: HostIx, at: Duration) -> usize {
    starts.get(h).map_or(0, |s| {
        s.iter().filter(|&&t| t <= at).count().saturating_sub(1)
    })
}

/// The columns of the `peer_samples` table.
const PEER_SAMPLE_COLS: [cols::PeerSamples; 14] = [
    cols::PeerSamples::TMs,
    cols::PeerSamples::Node,
    cols::PeerSamples::Peer,
    cols::PeerSamples::SentBytes,
    cols::PeerSamples::ReceivedBytes,
    cols::PeerSamples::RequestsIn,
    cols::PeerSamples::RequestsOut,
    cols::PeerSamples::QueuedPush,
    cols::PeerSamples::QueuedAnswer,
    cols::PeerSamples::CwndBytes,
    cols::PeerSamples::FlightBytes,
    cols::PeerSamples::RttMs,
    cols::PeerSamples::CtoMs,
    cols::PeerSamples::Pending,
];

/// The columns of the `sockets` table.
const SOCKET_COLS: [cols::Sockets; 19] = [
    cols::Sockets::TMs,
    cols::Sockets::Node,
    cols::Sockets::Peer,
    cols::Sockets::RttUs,
    cols::Sockets::RttvarUs,
    cols::Sockets::MinRttUs,
    cols::Sockets::CwndSegments,
    cols::Sockets::SsthreshSegments,
    cols::Sockets::BytesSent,
    cols::Sockets::BytesAcked,
    cols::Sockets::BytesReceived,
    cols::Sockets::NotsentBytes,
    cols::Sockets::SegsOut,
    cols::Sockets::SegsIn,
    cols::Sockets::DataSegsOut,
    cols::Sockets::DataSegsIn,
    cols::Sockets::RetransSegments,
    cols::Sockets::DeliveryRateBps,
    cols::Sockets::PacingRateBps,
];

/// The columns of the `asks` table (see the [module docs](self)).
const ASK_COLS: [cols::Asks; 25] = [
    cols::Asks::TMs,
    cols::Asks::Node,
    cols::Asks::Honest,
    cols::Asks::Ask,
    cols::Asks::Round,
    cols::Asks::Peer,
    cols::Asks::PeerHonest,
    cols::Asks::Picked,
    cols::Asks::Declares,
    cols::Asks::Stream,
    cols::Asks::Seq,
    cols::Asks::TimeoutMs,
    cols::Asks::RttMs,
    cols::Asks::PredictedMs,
    cols::Asks::PredictedP90Ms,
    cols::Asks::PredictedP99Ms,
    cols::Asks::PredictedHorizonMs,
    cols::Asks::HaveMs,
    cols::Asks::ReleasedMs,
    cols::Asks::Outcome,
    cols::Asks::Reason,
    cols::Asks::TOutcomeMs,
    cols::Asks::ChannelOpenMs,
    cols::Asks::SinceMs,
    cols::Asks::PeerIncarnation,
];

/// A link's transport as the link tables name it.
fn link_kind(kind: strims_node::LinkKind) -> &'static str {
    strims_testbed::record::links::kind_name(kind).unwrap_or("other")
}

#[cfg(test)]
mod tests {
    use strims_ppspp::ParentWhy;
    use strims_wan::vocab;

    /// The `parents` table's reasons are the vocabulary's: [`ParentWhy`]'s
    /// names, in its order, are [`vocab::REASONS`].
    #[test]
    fn parent_reasons_are_the_vocabularys() {
        assert_eq!(ParentWhy::ALL.map(ParentWhy::name), vocab::REASONS);
    }

    /// A bin's offers are what came in it, whatever order they were logged
    /// in, and its burst the most in any 10 ms window from an offer of it,
    /// cut at its end; offers before the start count in none.
    #[test]
    fn offer_bins_count_each_bin_and_its_densest_10_ms() {
        let ms = |m: i64| strims_base::time::Duration::from_millis(m);
        let us = |u: i64| strims_base::time::Duration::from_micros(u);
        let start = ms(1000);
        let offers = [
            (ms(1000) + us(9_999), 300, 1),
            (ms(1000), 100, 1),
            (ms(1000) + us(5_000), 200, 2),
            (ms(1000) + ms(10), 400, 1),
            // A window from 95 ms reaches past the bin: what's in the bin.
            (ms(1000) + ms(95), 1000, 1),
            (ms(1000) + ms(100), 50, 1),
            (ms(500), 7, 1),
        ];
        let bins = super::offer_bins(&offers, start, ms(100), 3);
        assert_eq!(bins, [[2000, 6, 1000], [50, 1, 50], [0, 0, 0]]);
        // Without the 95 ms offer: the window from 5 ms holds 5, 9.999 and
        // 10 ms's; the one from 0 ends before 10 ms.
        let quiet = super::offer_bins(&offers[..4], start, ms(100), 1);
        assert_eq!(quiet, [[1000, 5, 900]]);
    }

    /// A node's rows keep the numbers they're given (a shaper replay of
    /// some of its packets, its source's), where `write_packets` numbers
    /// them in order; times count from the start.
    #[test]
    fn numbered_packets_keep_their_numbers() -> std::io::Result<()> {
        use crate::report::{PacketKind, PacketProto, PacketRecord};
        let ms = strims_base::time::Duration::from_millis;
        let row = |at: i64| PacketRecord {
            at: ms(at),
            sent: Some(ms(at + 1)),
            arrived: None,
            lost: None,
            peer: Some(1),
            link: None,
            proto: PacketProto::Tcp,
            ip_bytes: 1500,
            charged_bytes: Some(1514),
            kind: PacketKind::Data,
            range: None,
            resent: None,
            estimated: false,
            backlog_bytes: None,
        };
        let (a, b) = (row(10), row(30));
        let dir = std::env::temp_dir().join(format!("strims-numbered-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let col = |csv: &str, c: usize| -> Vec<String> {
            csv.lines()
                .skip(1)
                .map(|l| l.split(',').nth(c).unwrap_or_default().to_owned())
                .collect()
        };
        super::write_numbered_packets(&dir, ms(10), &[(0, vec![(0, &a), (2, &b)])])?;
        let got = super::read_table(&dir, "packets")?;
        assert_eq!(
            (col(&got, 1), col(&got, 2)),
            (
                vec!["0".into(), "2".into()],
                vec!["0".into(), "20000".into()]
            )
        );
        super::write_packets(&dir, ms(10), &[(0, &[a, b][..])])?;
        let got = super::read_table(&dir, "packets")?;
        assert_eq!(col(&got, 1), ["0", "1"]);
        std::fs::remove_dir_all(&dir)
    }
}
