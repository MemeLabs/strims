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
//! it can't know ([`crate::seed_pin`] with a case); or with a capture, loop
//! analysis or parent checks, which take the runner's tap.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, mpsc};

use sha2::{Digest, Sha256};
use strims_node::config::PpsppCapture;
use strims_ppspp::meter_log::{MeterInput, MeterLinkKind, MeterRecord, MeterReplay};
use strims_ppspp_capture::meter::{MeterEntry, VERSION, decode};
use strims_ppspp_capture::{Error, Reader, Record};

use crate::spec::{Fault, HostClass, HostIx, Scenario};

/// A judged run's list of its files (see the module docs).
pub const MANIFEST: &str = "meter-nodes.jsonl";
/// The files' list of a run that ended and wasn't judged.
pub const UNJUDGED: &str = "meter-nodes.unjudged.jsonl";
/// The period of the grid on Unix time that a node's meter sums over (its
/// 100 ms intervals). Hosts whose clocks are off true time by whole grids
/// ([`Scenario::clock_grid`]) sit alike on it.
pub const EXTRACT_GRID: strims_base::time::Duration = strims_base::time::Duration::from_millis(100);
/// The version of the manifest's layout.
const MANIFEST_VERSION: u64 = 1;
const EXTENSION: &str = "ppcap";

/// Why a run of `s` can't record a corpus (see the module docs).
fn check(s: &Scenario) -> Result<(), String> {
    if s.capture.is_some() || s.loops || s.parent_checks {
        return Err(
            "a meter capture takes the runner's tap: no capture, loops or parent checks".to_owned(),
        );
    }
    if let Some(pin) = s.seed_pin.as_ref().filter(|p| p.case.is_some()) {
        return Err(format!(
            "a meter capture takes no pinned seed: {pin} pins by what the seed can't know"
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

/// Reads the meter capture at `path`, handing every record of the log to `f` in
/// order. Returns whether the file ends inside a record, as one whose writer
/// was killed may. Errors: a log that lost a record or isn't of this version, a
/// node that was told a capacity, and any record a meter capture doesn't hold.
pub fn read(
    path: &Path,
    mut f: impl FnMut(MeterRecord) -> Result<(), String>,
) -> Result<bool, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut reader = Reader::new(BufReader::new(file)).map_err(|e| e.to_string())?;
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
                f(r)?;
            }
            MeterEntry::Lost(n) => return Err(format!("the log lost {n} records")),
        }
    }
    if !versioned {
        return Err("a log without its version".to_owned());
    }
    Ok(false)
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
    let vacuous = files.iter().all(|f| {
        f.problem.is_none() && f.replayed.as_ref().is_some_and(|r| r.main + r.uplink == 0)
    });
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
    let readings = r.main + r.uplink;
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
    /// ... and while it was the uplink meter.
    pub uplink: u64,
    /// Uplink readings that had a capacity.
    pub uplink_capacity: u64,
    /// Replayed readings that differ from the live ones in any bit, each
    /// meter's own: of the replay that follows the node's picks, every
    /// reading; and of the busy time's throughout
    /// ([`MeterReplay::busy`]), the readings before the node's first uplink
    /// one.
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
                } else {
                    if out.uplink == 0 {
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
