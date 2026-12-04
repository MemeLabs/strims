// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The nodes' meter logs on disk ([`Scenario::meter_capture`],
//! `STRIMS_SIM_METER_CAPTURE`), and their replay.
//!
//! # Files
//!
//! Each node and incarnation writes a meter capture
//! (`strims_ppspp_capture::Options::meter`) of its own into the run's
//! directory, which must be empty when the run starts. The signalling relay
//! ([`HostClass::Infra`]), which is of no swarm, has none. A file holds what
//! the node's meter was handed and the node knew; each reading the live meter
//! answered is beside its question, to check a replay by. Its times are the
//! node's clock's, off true time by the host's offset
//! (`Scenario::clock_skew`). It names no one, and its own name,
//! `<16 hex digits>.ppcap`, is a hash of the whole scenario, the seed, the
//! host and the incarnation: it tells no host, and isn't the same host's in
//! another run.
//!
//! A node that crashes, or is up when the run ends, is dropped with its
//! runner: its file is a prefix of its log, which replays as far as it goes.
//!
//! # The manifest
//!
//! A run that ends writes [`UNJUDGED`], which whoever judges the run
//! ([`judge`]; a sweep, by its row check) turns into [`MANIFEST`]: a line of
//! JSON with the layout's `version` and the run's `failure` (`null` if it
//! passed), then one a file: `file`, the `host` as the tables'
//! `meter_samples` numbers it (`node`), its `incarnation`, `t0_ns`, the time
//! the node's clock reads at the instant `meter_samples` counts `t_ms` from
//! (the first swarm's start), so that a record at `at` is at
//! `t_ms = (at - t0_ns) / 1e6`, the file's `records`, `readings`, `bytes` and
//! `sha256`, and whether the node `crashed` (or left abruptly) before the run
//! ended. The manifest is no input of a meter: it is what truth is joined by.
//!
//! [`replay_run`] takes a run only with the manifest of a run that passed,
//! its files as listed, and a reading in some file of it.
//!
//! # Extracted inputs
//!
//! [`extract`] makes of a file the one a meter's designer may read
//! (`<name>.ppcap.zst` in hack/meter-corpus's directories): a zstd stream of
//! a meter capture, whose header has the source's clock and the origin
//! [`EXTRACT_ORIGIN`] and nothing else, that holds the layout's version and
//! every record of the log, in order, without what [`strip`] takes out and
//! with its times moved ([`Rebase`]), and no other record (no peer, swarm or
//! channel). A file's first timed record is within an [`EXTRACT_GRID`] after
//! [`EXTRACT_ORIGIN`], whenever its node's clock read what. [`read`] reads it
//! as it does any `.zst` file:
//! `MeterRecord`s whose `read` is `None`. A replay applies them to a meter
//! ([`MeterReplay`]) and takes a reading at each
//! [`MeterInput::Info`], at its
//! record's `at`, the node's time. A file of a node that crashed is a prefix
//! of its log.
//!
//! A file may hold no reading: its node crashed, perhaps before its meter was
//! first asked, or never ticked it, as one that arrives or restarts just
//! before the run ends may not. A node that didn't crash and whose log has a
//! tick has a reading too, for the runner asks its meter in the call that
//! ticks it.
//!
//! # Refused runs
//!
//! A run fails, with no manifest, if a log lost a record, a node was told a
//! capacity, or a file didn't write or doesn't read back; and before it starts
//! if its directory isn't empty; if a node of a swarm is told its uplink or
//! may be (an upload cap below QoS's default, which the node takes as its
//! capacity, [`Fault::Uplink`], `Scenario`'s known uplink,
//! `STRIMS_SIM_KNOWN_UPLINK`); if the seed's allocation is pinned from what
//! it can't know ([`crate::seed_pin`] with a case); with a utilization margin
//! other than 1 ([`Scenario::margin`]), whose share of the capacity the meter
//! holds at and its log doesn't carry; or with a capture, loop analysis or
//! parent checks, which take the runner's tap.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, mpsc};

use sha2::{Digest, Sha256};
use strims_base::time::{Duration, Stamp, Time};
use strims_node::config::PpsppCapture;
use strims_ppspp::candidate_meter::input::Delivered;
use strims_ppspp::meter_log::{MeterInput, MeterLinkKind, MeterRecord, MeterReplay, MeterTick};
use strims_ppspp::{FrameRead, PushReadReport};
use strims_ppspp_capture::meter::{self, MeterEntry, VERSION, decode};
use strims_ppspp_capture::{Error, Header, Reader, Record, Writer};

use crate::spec::{Fault, HostClass, HostIx, Scenario};

/// A judged run's list of its files (see the module docs).
pub const MANIFEST: &str = "meter-nodes.jsonl";
/// The files' list of a run that ended and wasn't judged.
pub const UNJUDGED: &str = "meter-nodes.unjudged.jsonl";
/// The version of the manifest's layout.
const MANIFEST_VERSION: u64 = 1;
const EXTENSION: &str = "ppcap";

/// Why a run of `s` can't record a corpus (see the module docs).
fn check(s: &Scenario) -> Result<(), String> {
    if s.capture.is_some() || s.loops || s.parent_checks || s.decisions.is_some() {
        return Err(
            "a meter capture takes the runner's tap: no capture, loops, parent checks or decisions"
                .to_owned(),
        );
    }
    if let Some(pin) = s.seed_pin.as_ref().filter(|p| p.case.is_some()) {
        return Err(format!(
            "a meter capture takes no pinned seed: {pin} pins by what the seed can't know"
        ));
    }
    if let Some(m) = s.margin.filter(|&m| m != 1.0) {
        return Err(format!(
            "a meter capture takes no utilization margin: at {m} the meter holds at a share its log doesn't carry"
        ));
    }
    let captured = s.hosts.iter().filter(|h| h.class != HostClass::Infra);
    for h in captured {
        let capped = h.uplink.is_some_and(|l| l < strims_qos::DEFAULT_RATE_LIMIT);
        if capped || h.upload_capacity.is_some() || h.upload_capacity_live {
            return Err(format!(
                "a meter capture takes no node that is told its uplink: {} is, by an upload cap or its capacity",
                h.name
            ));
        }
    }
    if s.faults
        .iter()
        .any(|f| matches!(f.fault, Fault::Uplink(..)))
    {
        return Err(
            "a meter capture takes no Fault::Uplink, which tells a node its uplink".to_owned(),
        );
    }
    Ok(())
}

/// Before a run of `s`: refuses one that can't record a corpus, and takes its
/// directory, which no other run may have written in.
pub(crate) fn prepare(s: &Scenario) -> Result<(), String> {
    let Some(dir) = &s.meter_capture else {
        return Ok(());
    };
    check(s)?;
    let at = |e: io::Error| format!("meter capture: {}: {e}", dir.display());
    std::fs::create_dir_all(dir).map_err(at)?;
    if std::fs::read_dir(dir).map_err(at)?.next().is_some() {
        return Err(format!(
            "meter capture: {} isn't empty: a run takes a directory of its own",
            dir.display()
        ));
    }
    // Of two runs that found it empty at once, one makes this.
    File::create_new(dir.join(UNJUDGED)).map_err(at)?;
    Ok(())
}

/// Writes the manifest of the run in `dir`, which ended: `failure` is why it
/// failed, `None` if it passed.
pub fn judge(dir: &Path, failure: Option<&str>) -> Result<(), String> {
    let at = |p: &Path, e: io::Error| format!("meter capture: {}: {e}", p.display());
    let unjudged = dir.join(UNJUDGED);
    let files = std::fs::read_to_string(&unjudged).map_err(|e| at(&unjudged, e))?;
    let head = serde_json::json!({"version": MANIFEST_VERSION, "failure": failure});
    let path = dir.join(MANIFEST);
    std::fs::write(&path, format!("{head}\n{files}")).map_err(|e| at(&path, e))?;
    std::fs::remove_file(&unjudged).map_err(|e| at(&unjudged, e))
}

/// A file as the manifest lists it (see the module docs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestFile {
    pub file: String,
    pub host: HostIx,
    pub incarnation: u32,
    pub t0_ns: i64,
    pub records: u64,
    pub readings: u64,
    pub bytes: u64,
    pub sha256: String,
    pub crashed: bool,
}

impl ManifestFile {
    fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "file": self.file,
            "host": self.host,
            "incarnation": self.incarnation,
            "t0_ns": self.t0_ns,
            "records": self.records,
            "readings": self.readings,
            "bytes": self.bytes,
            "sha256": self.sha256,
            "crashed": self.crashed,
        })
    }

    fn parse(v: &serde_json::Value) -> Option<ManifestFile> {
        let text = |k: &str| Some(v.get(k)?.as_str()?.to_owned());
        let n = |k: &str| v.get(k)?.as_u64();
        Some(ManifestFile {
            file: text("file")?,
            host: usize::try_from(n("host")?).ok()?,
            incarnation: u32::try_from(n("incarnation")?).ok()?,
            t0_ns: v.get("t0_ns")?.as_i64()?,
            records: n("records")?,
            readings: n("readings")?,
            bytes: n("bytes")?,
            sha256: text("sha256")?,
            crashed: v.get("crashed")?.as_bool()?,
        })
    }
}

/// A judged run's manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// Why the run failed; `None` if it passed.
    pub failure: Option<String>,
    pub files: Vec<ManifestFile>,
}

/// Reads the manifest of the run in `dir`.
pub fn manifest(dir: &Path) -> Result<Manifest, String> {
    let path = dir.join(MANIFEST);
    let bad = |what: &str| format!("{}: {what}", path.display());
    let text = std::fs::read_to_string(&path).map_err(|e| bad(&e.to_string()))?;
    let mut lines = text
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).map_err(|e| bad(&e.to_string())));
    let head = lines.next().ok_or_else(|| bad("empty"))??;
    if head.get("version").and_then(serde_json::Value::as_u64) != Some(MANIFEST_VERSION) {
        return Err(bad("not a manifest of this version"));
    }
    let failure = match head.get("failure") {
        Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(f)) => Some(f.clone()),
        _ => return Err(bad("no word of whether the run passed")),
    };
    let files = lines
        .map(|l| ManifestFile::parse(&l?).ok_or_else(|| bad("a line that lists no file")))
        .collect::<Result<_, _>>()?;
    Ok(Manifest { failure, files })
}

/// One file a node opened.
#[derive(Debug)]
struct Opened {
    host: HostIx,
    incarnation: u32,
    file: String,
}

/// The first thing that went wrong with a run's files.
type Failure = Arc<OnceLock<String>>;

/// The meter captures of one run.
#[derive(Debug)]
pub(crate) struct MeterFiles {
    dir: PathBuf,
    /// A digest of the run, which the files' names are made from.
    run: [u8; 32],
    tx: mpsc::Sender<Opened>,
    rx: mpsc::Receiver<Opened>,
    failed: Failure,
}

impl MeterFiles {
    /// Captures of the run of `s` with `seed` into `dir`, which [`prepare`]
    /// took.
    pub(crate) fn new(dir: &Path, s: &Scenario, seed: u64) -> MeterFiles {
        let (tx, rx) = mpsc::channel();
        // Not the directory, so a run's files have the same names anywhere.
        let mut s = s.clone();
        s.meter_capture = None;
        let mut hash = Sha256::new();
        hash.update(b"strims meter capture");
        hash.update(seed.to_le_bytes());
        hash.update(format!("{s:?}"));
        MeterFiles {
            dir: dir.to_owned(),
            run: hash.finalize().into(),
            tx,
            rx,
            failed: Failure::default(),
        }
    }

    /// The node option that captures host `h`'s `incarnation`.
    pub(crate) fn capture(&self, h: HostIx, incarnation: u32) -> PpsppCapture {
        let mut hash = Sha256::new();
        hash.update(self.run);
        hash.update((h as u64).to_le_bytes());
        hash.update(incarnation.to_le_bytes());
        let id = hex::encode(hash.finalize());
        let file = format!("{}.{EXTENSION}", id.get(..16).unwrap_or(&id));
        let path = self.dir.join(&file);
        let (tx, failed) = (self.tx.clone(), self.failed.clone());
        PpsppCapture {
            open: Arc::new(move |_, _| {
                let f = File::create_new(&path).inspect_err(|e| {
                    let _ = failed.set(format!("{}: {e}", path.display()));
                })?;
                let _ = tx.send(Opened {
                    host: h,
                    incarnation,
                    file: file.clone(),
                });
                Ok(Box::new(Checked {
                    w: BufWriter::new(f),
                    failed: failed.clone(),
                }))
            }),
            max_file_bytes: 0,
            tap: false,
            meter: true,
        }
    }

    /// Once every node is gone: reads each file back and lists them in
    /// [`UNJUDGED`], `t0` being the time a host's clock reads where the
    /// tables' times start, and `crashed` whether an incarnation of a host
    /// stopped before the run did.
    pub(crate) fn finish(
        &self,
        t0: impl Fn(HostIx) -> i64,
        crashed: impl Fn(HostIx, u32) -> bool,
    ) -> Result<(), String> {
        if let Some(e) = self.failed.get() {
            return Err(format!("meter capture: {e}"));
        }
        let mut opened: Vec<Opened> = self.rx.try_iter().collect();
        opened.sort_by_key(|o| (o.host, o.incarnation));
        let mut list = String::new();
        for o in opened {
            let path = self.dir.join(&o.file);
            let of = |e: String| format!("meter capture of host {} ({}): {e}", o.host, o.file);
            let (records, readings) = whole(&path).map_err(of)?;
            let (bytes, sha256) = digest(&path).map_err(of)?;
            let line = ManifestFile {
                host: o.host,
                incarnation: o.incarnation,
                t0_ns: t0(o.host),
                records,
                readings,
                bytes,
                sha256,
                crashed: crashed(o.host, o.incarnation),
                file: o.file,
            };
            list.push_str(&line.json().to_string());
            list.push('\n');
        }
        let path = self.dir.join(UNJUDGED);
        std::fs::write(&path, list).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// A capture file's writer, which keeps its first failure: a capture that
/// fails stops writing, and a dropped node's last bytes are flushed with no one
/// to tell.
struct Checked {
    w: BufWriter<File>,
    failed: Failure,
}

impl Checked {
    fn note<T>(&self, r: io::Result<T>) -> io::Result<T> {
        r.inspect_err(|e| {
            let _ = self.failed.set(e.to_string());
        })
    }
}

impl Write for Checked {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let r = self.w.write(buf);
        self.note(r)
    }

    fn flush(&mut self) -> io::Result<()> {
        let r = self.w.flush();
        self.note(r)
    }
}

impl Drop for Checked {
    fn drop(&mut self) {
        let r = self.w.flush();
        let _ = self.note(r);
    }
}

/// Opens the capture at `path`, unpacking one whose name ends `.zst`.
fn open(path: &Path) -> Result<Reader<Box<dyn io::Read>>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let source: Box<dyn io::Read> = if path.extension().is_some_and(|x| x == "zst") {
        let unpacked = zstd::stream::read::Decoder::new(file).map_err(|e| e.to_string())?;
        Box::new(BufReader::new(unpacked))
    } else {
        Box::new(BufReader::new(file))
    };
    Reader::new(source).map_err(|e| e.to_string())
}

/// Reads the meter capture at `path`, handing every record of the log to `f` in
/// order. Returns whether the file ends inside a record, as one whose writer
/// was killed may. Errors: a log that lost a record or isn't of this version, a
/// node that was told a capacity, and any record a meter capture doesn't hold.
pub fn read(path: &Path, f: impl FnMut(MeterRecord) -> Result<(), String>) -> Result<bool, String> {
    let mut f = f;
    records(open(path)?, |_, r| f(r))
}

/// [`read`] as a candidate meter is handed the inputs
/// ([`strims_ppspp::candidate_meter`]): `f` takes the time and input of each
/// record whose input is [`Delivered`]. For whoever studies a node's inputs
/// to write one.
pub fn study(
    path: &Path,
    mut f: impl FnMut(Time, Delivered) -> Result<(), String>,
) -> Result<bool, String> {
    read(path, |r| {
        Delivered::new(r.input).map_or(Ok(()), |input| f(r.at, input))
    })
}

/// [`read`] of an unpacked capture, from `source`: `f` takes each record's
/// byte offset in it too, where the capture cut short holds the records
/// before it whole.
pub fn read_from(
    source: impl io::Read,
    f: impl FnMut(u64, MeterRecord) -> Result<(), String>,
) -> Result<bool, String> {
    records(Reader::new(source).map_err(|e| e.to_string())?, f)
}

fn records(
    mut reader: Reader<impl io::Read>,
    mut f: impl FnMut(u64, MeterRecord) -> Result<(), String>,
) -> Result<bool, String> {
    let mut versioned = false;
    while let Some(entry) = reader.next_record() {
        let entry = match entry {
            Ok(e) => e,
            Err(Error::Truncated { .. }) => return Ok(true),
            Err(e) => return Err(e.to_string()),
        };
        let offset = entry.offset;
        let body = match entry.record {
            Record::Meter(body) => body,
            Record::Peer { .. }
            | Record::PeerGone { .. }
            | Record::Swarm { .. }
            | Record::SwarmGone { .. }
            | Record::ChannelOpen { .. }
            | Record::ChannelClose { .. }
            | Record::TapLost { .. } => continue,
            _ => return Err(format!("record at {offset}: no meter capture's")),
        };
        match decode(entry.time, body).map_err(|e| format!("record at {offset}: {e}"))? {
            MeterEntry::Version(VERSION) if !versioned => versioned = true,
            MeterEntry::Version(v) => {
                return Err(format!("record at {offset}: version {v} of the log"));
            }
            _ if !versioned => return Err("a log without its version".to_owned()),
            MeterEntry::Record(r) => {
                if told(&r.input) {
                    return Err("the node was told a capacity".to_owned());
                }
                f(offset, r)?;
            }
            MeterEntry::Lost(n) => return Err(format!("the log lost {n} records")),
        }
    }
    if !versioned {
        return Err("a log without its version".to_owned());
    }
    Ok(false)
}

/// Takes out of `r` what a meter's designer isn't to see: the live meter's
/// answer ([`MeterRecord::read`]) and each budget's measured slots, the busy
/// time meter's reading of the uplink. Nothing else in a record names a
/// node, run or seed, or tells it a capacity ([`read`] refuses a hint).
pub fn strip(r: &mut MeterRecord) {
    r.read = None;
    if let MeterInput::Tick(t) = &mut r.input {
        for budget in t.swarms.iter_mut().filter_map(|s| s.budget.as_mut()) {
            budget.slots = 0;
        }
    }
}

/// Where an extracted file's times start.
pub const EXTRACT_ORIGIN: Time = Time::from_unix_nanos(1_000_000_000_000_000);

/// The period of the grid on Unix time that a node's meter sums over (its
/// 100 ms intervals): times are moved by whole multiples of it, so that a
/// replay reads what the node's meter did.
pub const EXTRACT_GRID: Duration = Duration::from_millis(100);

/// Moves a file's times, record by record in order. A node's clock reads true
/// time off by its host's skew and its run's epoch phase, and its stamps count
/// from its start: either would tell hosts and runs apart. Spans of one file's
/// clock stay as they were, and so do its stamps'.
///
/// The first timed record is moved by whole [`EXTRACT_GRID`]s to within one
/// after [`EXTRACT_ORIGIN`]. What is left of its time is its place in the
/// node's clock's grid, which tells nothing of the host only where the hosts'
/// clocks are off true time by whole grids ([`Scenario::clock_grid`]). Stamps
/// count from [`EXTRACT_ORIGIN`]: the first frame stamped reads, as a time
/// past it, what its record's time does.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rebase {
    /// What is taken off every time: set by the first timed record.
    shift: Option<Duration>,
    /// What is taken off every stamp, ns: set by the first stamp.
    stamps: Option<i64>,
}

impl Rebase {
    /// What is taken off the times, once a record had one.
    pub fn shift(&self) -> Option<Duration> {
        self.shift
    }

    /// Moves every time and stamp of `r`.
    pub fn apply(&mut self, r: &mut MeterRecord) -> Result<(), String> {
        if !r.at.is_nil() {
            let shift = *self.shift.get_or_insert_with(|| {
                let grid = EXTRACT_GRID.as_nanos();
                let off = (r.at - EXTRACT_ORIGIN).as_nanos();
                Duration::from_nanos(off.div_euclid(grid) * grid)
            });
            r.at -= shift;
        }
        let at = r.at;
        // Every kind and every field, so that a new time can't be left as it
        // is.
        match &mut r.input {
            MeterInput::PeerRemoved { peer: _, clock } => self.time(clock)?,
            MeterInput::Tick(t) => {
                let MeterTick {
                    links,
                    reports,
                    hint: _,
                    reads_unsent: _,
                    swarms: _,
                    channels: _,
                } = &mut **t;
                for path in links.iter_mut().filter_map(|(_, p)| p.as_mut()) {
                    self.time(&mut path.at)?;
                }
                for PushReadReport {
                    peer: _,
                    swarm: _,
                    at,
                    units: _,
                } in reports
                {
                    self.time(at)?;
                }
            }
            MeterInput::Received {
                peer: _,
                read:
                    FrameRead {
                        started,
                        read,
                        len: _,
                    },
            } => {
                for stamp in [read, started].into_iter().flatten() {
                    self.stamp(stamp, at)?;
                }
            }
            MeterInput::Hint(_)
            | MeterInput::Meter(_)
            | MeterInput::PeerAdded(_)
            | MeterInput::Link { .. }
            | MeterInput::SwarmAdded { .. }
            | MeterInput::SwarmRemoved(_)
            | MeterInput::Taken { .. }
            | MeterInput::Control { .. }
            | MeterInput::Wrote { .. }
            | MeterInput::LinkWritten { .. }
            | MeterInput::Queued { .. }
            | MeterInput::Info
            | MeterInput::Unsent { .. }
            | MeterInput::Pushed { .. } => {}
        }
        Ok(())
    }

    fn time(&self, t: &mut Time) -> Result<(), String> {
        if !t.is_nil() {
            *t -= self.shift.ok_or("a time before the log's first")?;
        }
        Ok(())
    }

    fn stamp(&mut self, s: &mut Stamp, at: Time) -> Result<(), String> {
        let base = match self.stamps {
            Some(base) => base,
            None => {
                if at.is_nil() {
                    return Err("a stamp before the log's first time".to_owned());
                }
                let base = s.as_nanos().wrapping_sub((at - EXTRACT_ORIGIN).as_nanos());
                *self.stamps.insert(base)
            }
        };
        *s = Stamp::from_nanos(s.as_nanos().wrapping_sub(base));
        Ok(())
    }
}

/// What [`extract`] wrote of one file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extracted {
    pub records: u64,
    pub readings: u64,
    /// The first and last times written, of the records that have one ...
    pub first_ns: Option<i64>,
    pub last_ns: Option<i64>,
    /// ... and what was taken off the node's to make them ([`Rebase`]), ns:
    /// it tells the node's clock, so it is no input of a meter.
    pub shift_ns: Option<i64>,
    /// The source ends inside a record.
    pub truncated: bool,
}

/// Writes the inputs of the meter capture `src` to `dst`, a new file (see the
/// module docs). Errors as [`read`] does, and if a meter replaying the
/// written records doesn't read what the node's did: the inputs left must be
/// all it took.
pub fn extract(src: &Path, dst: &Path) -> Result<Extracted, String> {
    let clock = open(src)?.header().clock;
    let at = |e: io::Error| format!("{}: {e}", dst.display());
    let file = File::create_new(dst).map_err(at)?;
    let packed = zstd::stream::write::Encoder::new(BufWriter::new(file), 3).map_err(at)?;
    let origin = EXTRACT_ORIGIN;
    let head = Header {
        clock,
        origin,
        file: 0,
        node: &[],
        label: "",
    };
    let mut writer = Writer::new(packed, &head).map_err(at)?;
    let mut body = Vec::new();
    meter::encode_version(&mut body);
    writer.write(origin, &Record::Meter(&body)).map_err(at)?;
    let mut out = Extracted::default();
    let mut live = MeterReplay::live();
    let mut time = origin;
    let mut rebase = Rebase::default();
    out.truncated = read(src, |mut r| {
        let was = r.read;
        strip(&mut r);
        rebase.apply(&mut r)?;
        out.records += 1;
        let answered = live.apply(&r);
        if matches!(r.input, MeterInput::Info) {
            out.readings += 1;
            let was = was.ok_or("a question without the live answer")?;
            if !answered.is_some_and(|got| was.same_bits(&got)) {
                return Err(format!(
                    "record {}: the inputs alone don't give the node's reading",
                    out.records - 1
                ));
            }
        }
        if !r.at.is_nil() {
            time = r.at;
            out.first_ns.get_or_insert(r.at.unix_nanos());
            out.last_ns = Some(r.at.unix_nanos());
        }
        body.clear();
        meter::encode(&r, time, &mut body);
        writer.write(time, &Record::Meter(&body)).map_err(at)
    })?;
    let mut done = writer.into_inner().finish().map_err(at)?;
    done.flush().map_err(at)?;
    out.shift_ns = rebase.shift().map(|d| d.as_nanos());
    Ok(out)
}

/// Whether `input` tells the meter a capacity: truth, in a sim.
fn told(input: &MeterInput) -> bool {
    match input {
        MeterInput::Hint(hint) => hint.is_some(),
        MeterInput::Tick(t) => t.hint.is_some(),
        _ => false,
    }
}

/// A file's records and readings, if it is whole.
fn whole(path: &Path) -> Result<(u64, u64), String> {
    let (mut records, mut readings) = (0, 0);
    let truncated = read(path, |r| {
        records += 1;
        readings += u64::from(matches!(r.input, MeterInput::Info));
        Ok(())
    })?;
    if truncated {
        return Err("it ends inside a record".to_owned());
    }
    Ok((records, readings))
}

/// A file's bytes and their SHA-256.
fn digest(path: &Path) -> Result<(u64, String), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    Ok((bytes.len() as u64, hex::encode(Sha256::digest(&bytes))))
}

/// The run directories at and below `path`: those with a capture or a list of
/// them.
pub fn runs(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let (entries, captured) = entries(path)?;
    if captured || path.join(MANIFEST).exists() || path.join(UNJUDGED).exists() {
        out.push(path.to_owned());
    }
    for p in entries.iter().filter(|p| p.is_dir()) {
        runs(p, out)?;
    }
    Ok(())
}

/// A directory's entries in order, and whether any is a capture.
fn entries(dir: &Path) -> Result<(Vec<PathBuf>, bool), String> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .and_then(|d| d.map(|e| e.map(|e| e.path())).collect())
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    entries.sort();
    let captured = entries
        .iter()
        .any(|p| p.extension().is_some_and(|x| x == EXTENSION));
    Ok((entries, captured))
}

/// What replaying one file of a run gave.
#[derive(Clone, Debug)]
pub struct FileReplay {
    pub listed: ManifestFile,
    /// `None` if the file doesn't read.
    pub replayed: Option<Replayed>,
    /// Why the file doesn't pass: it isn't the one the manifest lists, ends
    /// inside a record, has no reading though its node ticked its meter and
    /// didn't crash, or replays to a reading that differs.
    pub problem: Option<String>,
}

/// Replays every file of the run in `dir`. Errors: no manifest of a run that
/// passed, no files, captures that aren't the ones it lists, and files that
/// all pass with no reading among them.
pub fn replay_run(dir: &Path) -> Result<Vec<FileReplay>, String> {
    let m = manifest(dir)?;
    let at = dir.display();
    if let Some(f) = m.failure {
        return Err(format!("{at}: the run failed: {f}"));
    }
    let listed: BTreeSet<&str> = m.files.iter().map(|f| f.file.as_str()).collect();
    if listed.is_empty() || listed.len() != m.files.len() {
        return Err(format!("{at}: the manifest lists no files, or one twice"));
    }
    let (entries, _) = entries(dir)?;
    let found: BTreeSet<&str> = entries
        .iter()
        .filter(|p| p.extension().is_some_and(|x| x == EXTENSION))
        .filter_map(|p| p.file_name()?.to_str())
        .collect();
    if listed != found {
        let missing: Vec<_> = listed.difference(&found).collect();
        let extra: Vec<_> = found.difference(&listed).collect();
        return Err(format!(
            "{at}: the captures aren't the manifest's: missing {missing:?}, not listed {extra:?}"
        ));
    }
    let files: Vec<FileReplay> = m
        .files
        .into_iter()
        .map(|listed| {
            let path = dir.join(&listed.file);
            let replayed = replay(&path);
            let problem = problem(&path, &listed, &replayed);
            FileReplay {
                listed,
                replayed: replayed.ok(),
                problem,
            }
        })
        .collect();
    let vacuous = files
        .iter()
        .all(|f| f.problem.is_none() && f.replayed.as_ref().is_some_and(|r| r.readings() == 0));
    if vacuous {
        return Err(format!("{at}: no reading to check in any file"));
    }
    Ok(files)
}

fn problem(
    path: &Path,
    listed: &ManifestFile,
    replayed: &Result<Replayed, String>,
) -> Option<String> {
    let r = match replayed {
        Ok(r) => r,
        Err(e) => return Some(e.clone()),
    };
    let readings = r.readings();
    if r.truncated {
        return Some("it ends inside a record".to_owned());
    }
    if (r.records, readings) != (listed.records, listed.readings) {
        return Some(format!(
            "{} records and {readings} readings, listed {} and {}",
            r.records, listed.records, listed.readings
        ));
    }
    match digest(path) {
        Ok((bytes, sha256)) if bytes == listed.bytes && sha256 == listed.sha256 => {}
        Ok((bytes, _)) => {
            return Some(format!(
                "not the file listed: {bytes} bytes, listed {}, or other ones",
                listed.bytes
            ));
        }
        Err(e) => return Some(e),
    }
    if readings == 0 && r.ticked && !listed.crashed {
        return Some("no reading to check, though the node ticked its meter".to_owned());
    }
    (r.mismatches > 0).then(|| format!("{} readings differ", r.mismatches))
}

/// What replaying one meter capture gave.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Replayed {
    pub records: u64,
    /// Readings the node's meter answered while it was the busy time's ...
    pub main: u64,
    /// ... and while it was the uplink meter ...
    pub uplink: u64,
    /// ... and while it was the carried meter.
    pub carried: u64,
    /// Uplink readings that had a capacity.
    pub uplink_capacity: u64,
    /// Replayed readings that differ from the live ones in any bit, each
    /// meter's own: of the replay that follows the node's picks, every
    /// reading; and of the busy time's throughout
    /// ([`MeterReplay::busy`]), the readings before the node's first one of
    /// another meter.
    pub mismatches: u64,
    /// The first of them.
    pub first_mismatch: Option<String>,
    /// The file ends inside a record.
    pub truncated: bool,
    /// The log has a tick of the meter.
    pub ticked: bool,
    /// The most hybrid swarms of a tick.
    pub swarms: usize,
    /// It seeded a hybrid swarm ...
    pub seeded: bool,
    /// ... and had a child in one it didn't seed.
    pub forwarded: bool,
    /// Its links by kind.
    pub tcp_links: u64,
    pub channel_links: u64,
}

impl Replayed {
    /// The readings, whichever meter answered.
    pub fn readings(&self) -> u64 {
        self.main + self.uplink + self.carried
    }

    /// The node's role over the file.
    pub fn role(&self) -> &'static str {
        match (self.seeded, self.forwarded, self.swarms > 1) {
            (true, true, _) => "seed-and-relay",
            (true, false, false) => "seed",
            (true, false, true) => "multi-swarm-seed",
            (false, true, false) => "relay",
            (false, true, true) => "multi-swarm-relay",
            (false, false, false) => "leaf",
            (false, false, true) => "multi-swarm-leaf",
        }
    }
}

/// Replays the meter capture at `path` through the node's own meters and
/// compares what they read with what the node's did.
pub fn replay(path: &Path) -> Result<Replayed, String> {
    let mut live = MeterReplay::live();
    let mut busy = MeterReplay::busy();
    let mut out = Replayed::default();
    out.truncated = read(path, |r| {
        let index = out.records;
        out.records += 1;
        let (answered, by_busy) = (live.apply(&r), busy.apply(&r));
        match &r.input {
            MeterInput::Info => {
                let was = r.read.ok_or("a question without the live answer")?;
                let mut differs = |meter: &str, got: Option<_>| {
                    if got.is_some_and(|got| was.same_bits(&got)) {
                        return;
                    }
                    out.mismatches += 1;
                    out.first_mismatch.get_or_insert_with(|| {
                        format!(
                            "record {index} at {}: {meter} reads {got:?}, live {was:?}",
                            r.at.unix_nanos()
                        )
                    });
                };
                differs("the replay", answered);
                if was.by_uplink() {
                    out.uplink += 1;
                    out.uplink_capacity += u64::from(was.capacity().is_some());
                } else if was.by_carried() {
                    out.carried += 1;
                } else {
                    if out.uplink + out.carried == 0 {
                        differs("the busy time's meter", by_busy);
                    }
                    out.main += 1;
                }
            }
            MeterInput::Tick(t) => {
                out.ticked = true;
                out.swarms = out.swarms.max(t.swarms.len());
                for s in &t.swarms {
                    out.seeded |= s.seed;
                    out.forwarded |= !s.seed && s.children.iter().any(|&c| c > 0);
                }
            }
            MeterInput::Link { kind, .. } => match kind {
                MeterLinkKind::DataChannel => out.channel_links += 1,
                _ => out.tcp_links += 1,
            },
            _ => {}
        }
        Ok(())
    })?;
    Ok(out)
}
