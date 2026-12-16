// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A run's directory: its job and tables, as the sim lab ingests them
//! (`simdb.py relayload`): each table `<name>.csv` beside its
//! `<name>.schema.json`, and `job.json` holding the run's key, cell, arm,
//! seed, settings and row.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::fields::cols::{
    RelayloadSeconds, RelayloadSteps, RelayloadStreamSeconds, RelayloadViewers,
};
use crate::fields::{Column, JsonRow, Key, RowInt, RowNum, RowText, ZSTD};

/// The sim name the lab knows this tool's runs by.
pub const SIM: &str = "relayload";

/// A CSV cell.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cell {
    Int(Option<i64>),
    Num(Option<f64>),
    Bool(bool),
}

impl Cell {
    fn write(self, out: &mut impl Write) -> io::Result<()> {
        match self {
            Cell::Int(Some(v)) => write!(out, "{v}"),
            Cell::Num(Some(v)) if v.is_finite() => write!(out, "{v}"),
            Cell::Bool(v) => write!(out, "{v}"),
            Cell::Int(None) | Cell::Num(_) => Ok(()),
        }
    }
}

fn int(v: impl Into<i64>) -> Cell {
    Cell::Int(Some(v.into()))
}

fn opt(v: Option<i64>) -> Cell {
    Cell::Int(v)
}

/// A row of one of the tables: its cells, each with its column, in the
/// table's order.
trait TableRow {
    type Col: Column;
    fn cells(&self) -> Vec<(Self::Col, Cell)>;
}

/// One second of the run ([`RelayloadSeconds`]); `None` is an empty cell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SecondRow {
    pub t_s: i64,
    pub step: u32,
    pub viewers: u32,
    pub viewers_playing: u32,
    pub written_bps: Option<i64>,
    pub nic_tx_bps: Option<i64>,
    pub nic_tx_pps: Option<i64>,
    pub relay_cpu: Option<f64>,
    pub relay_thread_max_cpu: Option<f64>,
    pub host_cpu: Option<f64>,
    pub host_steal_cpu: Option<f64>,
    pub links: Option<i64>,
    pub transmit_pending_bytes: Option<i64>,
    pub queue_dropped: Option<i64>,
    pub sheds_sent: Option<i64>,
    pub stale_drops: Option<i64>,
    pub memory_bytes: Option<i64>,
    pub loadgen_cpu: Option<f64>,
    pub lag_p50_ms: Option<i64>,
    pub lag_p99_ms: Option<i64>,
    pub stalled_viewers: u32,
}

impl TableRow for SecondRow {
    type Col = RelayloadSeconds;
    fn cells(&self) -> Vec<(RelayloadSeconds, Cell)> {
        use RelayloadSeconds as C;
        vec![
            (C::TS, int(self.t_s)),
            (C::Step, int(self.step)),
            (C::Viewers, int(self.viewers)),
            (C::ViewersPlaying, int(self.viewers_playing)),
            (C::WrittenBps, opt(self.written_bps)),
            (C::NicTxBps, opt(self.nic_tx_bps)),
            (C::NicTxPps, opt(self.nic_tx_pps)),
            (C::RelayCpu, Cell::Num(self.relay_cpu)),
            (C::RelayThreadMaxCpu, Cell::Num(self.relay_thread_max_cpu)),
            (C::HostCpu, Cell::Num(self.host_cpu)),
            (C::HostStealCpu, Cell::Num(self.host_steal_cpu)),
            (C::Links, opt(self.links)),
            (C::TransmitPendingBytes, opt(self.transmit_pending_bytes)),
            (C::QueueDropped, opt(self.queue_dropped)),
            (C::ShedsSent, opt(self.sheds_sent)),
            (C::StaleDrops, opt(self.stale_drops)),
            (C::MemoryBytes, opt(self.memory_bytes)),
            (C::LoadgenCpu, Cell::Num(self.loadgen_cpu)),
            (C::LagP50Ms, opt(self.lag_p50_ms)),
            (C::LagP99Ms, opt(self.lag_p99_ms)),
            (C::StalledViewers, int(self.stalled_viewers)),
        ]
    }
}

/// A profile stream in a second of the run ([`RelayloadStreamSeconds`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamSecondRow {
    pub stream: u32,
    pub t_s: i64,
    /// The stream's nominal rate, in bytes per second.
    pub stream_bps: i64,
    pub weight: Option<i64>,
    pub fixed_viewers: Option<i64>,
    pub viewers: u32,
    pub viewers_playing: u32,
    pub upload_bps: Option<i64>,
    pub sheds_sent: Option<i64>,
    pub stale_drops: Option<i64>,
    pub lag_p50_ms: Option<i64>,
    pub lag_p99_ms: Option<i64>,
    pub stalled_viewers: u32,
}

impl TableRow for StreamSecondRow {
    type Col = RelayloadStreamSeconds;
    fn cells(&self) -> Vec<(RelayloadStreamSeconds, Cell)> {
        use RelayloadStreamSeconds as C;
        vec![
            (C::Stream, int(self.stream)),
            (C::TS, int(self.t_s)),
            (C::StreamBps, int(self.stream_bps)),
            (C::Weight, opt(self.weight)),
            (C::FixedViewers, opt(self.fixed_viewers)),
            (C::Viewers, int(self.viewers)),
            (C::ViewersPlaying, int(self.viewers_playing)),
            (C::UploadBps, opt(self.upload_bps)),
            (C::ShedsSent, opt(self.sheds_sent)),
            (C::StaleDrops, opt(self.stale_drops)),
            (C::LagP50Ms, opt(self.lag_p50_ms)),
            (C::LagP99Ms, opt(self.lag_p99_ms)),
            (C::StalledViewers, int(self.stalled_viewers)),
        ]
    }
}

/// A ramp step's window ([`RelayloadSteps`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StepRow {
    pub step: u32,
    pub viewers: u32,
    pub window_start_s: i64,
    pub window_end_s: i64,
    pub written_bps: Option<i64>,
    pub nic_tx_bps: Option<i64>,
    pub nic_tx_pps: Option<i64>,
    pub relay_cpu: Option<f64>,
    pub relay_thread_max_cpu: Option<f64>,
    pub host_steal_cpu: Option<f64>,
    pub loadgen_cpu: Option<f64>,
    pub lag_p50_ms: Option<i64>,
    pub lag_p99_ms: Option<i64>,
    pub stalled_share: Option<f64>,
    pub late_share: Option<f64>,
    pub worst_stream: Option<i64>,
    pub worst_stream_stalled_share: Option<f64>,
    pub worst_stream_late_share: Option<f64>,
    pub healthy: bool,
}

impl TableRow for StepRow {
    type Col = RelayloadSteps;
    fn cells(&self) -> Vec<(RelayloadSteps, Cell)> {
        use RelayloadSteps as C;
        vec![
            (C::Step, int(self.step)),
            (C::Viewers, int(self.viewers)),
            (C::WindowStartS, int(self.window_start_s)),
            (C::WindowEndS, int(self.window_end_s)),
            (C::WrittenBps, opt(self.written_bps)),
            (C::NicTxBps, opt(self.nic_tx_bps)),
            (C::NicTxPps, opt(self.nic_tx_pps)),
            (C::RelayCpu, Cell::Num(self.relay_cpu)),
            (C::RelayThreadMaxCpu, Cell::Num(self.relay_thread_max_cpu)),
            (C::HostStealCpu, Cell::Num(self.host_steal_cpu)),
            (C::LoadgenCpu, Cell::Num(self.loadgen_cpu)),
            (C::LagP50Ms, opt(self.lag_p50_ms)),
            (C::LagP99Ms, opt(self.lag_p99_ms)),
            (C::StalledShare, Cell::Num(self.stalled_share)),
            (C::LateShare, Cell::Num(self.late_share)),
            (C::WorstStream, opt(self.worst_stream)),
            (
                C::WorstStreamStalledShare,
                Cell::Num(self.worst_stream_stalled_share),
            ),
            (
                C::WorstStreamLateShare,
                Cell::Num(self.worst_stream_late_share),
            ),
            (C::Healthy, Cell::Bool(self.healthy)),
        ]
    }
}

/// A viewer in a step ([`RelayloadViewers`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewerRow {
    pub viewer: u32,
    pub step: u32,
    pub stream: u32,
    pub joined_ms: i64,
    pub startup_ms: Option<i64>,
    pub counted: bool,
    pub units: u64,
    pub late_units: u64,
    pub stall_ms: i64,
    pub lag_p99_ms: Option<i64>,
    pub served_bytes: u64,
}

impl TableRow for ViewerRow {
    type Col = RelayloadViewers;
    fn cells(&self) -> Vec<(RelayloadViewers, Cell)> {
        use RelayloadViewers as C;
        let big = |v: u64| int(i64::try_from(v).unwrap_or(i64::MAX));
        vec![
            (C::Viewer, int(self.viewer)),
            (C::Step, int(self.step)),
            (C::Stream, int(self.stream)),
            (C::JoinedMs, int(self.joined_ms)),
            (C::StartupMs, opt(self.startup_ms)),
            (C::Counted, Cell::Bool(self.counted)),
            (C::Units, big(self.units)),
            (C::LateUnits, big(self.late_units)),
            (C::StallMs, int(self.stall_ms)),
            (C::LagP99Ms, opt(self.lag_p99_ms)),
            (C::ServedBytes, big(self.served_bytes)),
        ]
    }
}

/// The run's row, `job.json`'s `row`; `None` is null.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunRow {
    pub relay_cpus: u32,
    pub loadgen_cpus: u32,
    pub profile_streams: u32,
    /// The profile's streams' nominal rates summed, in bytes per second.
    pub profile_bps: u64,
    pub knee_viewers: Option<u32>,
    pub knee_written_bps: Option<i64>,
    pub knee_nic_tx_bps: Option<i64>,
    pub knee_nic_tx_pps: Option<i64>,
    pub knee_relay_cpu: Option<f64>,
    pub knee_relay_thread_max_cpu: Option<f64>,
    /// [`crate::ramp::bound`]'s.
    pub bound: String,
    pub viewer_served_bytes: u64,
}

impl RunRow {
    /// The row's JSON object.
    pub fn json(&self) -> String {
        let mut j = JsonRow::default();
        j.int(RowInt::RelayCpus, self.relay_cpus)
            .int(RowInt::LoadgenCpus, self.loadgen_cpus)
            .int(RowInt::ProfileStreams, self.profile_streams)
            .int(RowInt::ProfileBps, self.profile_bps)
            .int(RowInt::KneeViewers, self.knee_viewers)
            .int(RowInt::KneeWrittenBps, self.knee_written_bps)
            .int(RowInt::KneeNicTxBps, self.knee_nic_tx_bps)
            .int(RowInt::KneeNicTxPps, self.knee_nic_tx_pps)
            .num(
                RowNum::KneeRelayCpu,
                self.knee_relay_cpu.unwrap_or(f64::NAN),
            )
            .num(
                RowNum::KneeRelayThreadMaxCpu,
                self.knee_relay_thread_max_cpu.unwrap_or(f64::NAN),
            )
            .str(RowText::Bound, &self.bound)
            .int(RowInt::ViewerServedBytes, self.viewer_served_bytes);
        j.finish()
    }
}

/// A run's identity, as the lab's store keeps a job: `job.json` less its
/// row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    /// The run's key, unique to the run.
    pub k: String,
    pub test: String,
    pub cell: String,
    pub arm: String,
    pub seed: u64,
    /// The run's settings, `RELAYLOAD_` names.
    pub env: BTreeMap<String, String>,
    pub commit: Option<String>,
    pub dirty: Option<bool>,
    /// The relay binary's sha256.
    pub binary_sha256: Option<String>,
    pub wall_s: f64,
    /// When the run started, RFC 3339 in UTC ([`rfc3339`]).
    pub at: String,
}

#[derive(Serialize)]
struct JobJson<'a> {
    k: &'a str,
    sim: &'a str,
    test: &'a str,
    cell: &'a str,
    arm: &'a str,
    seed: u64,
    env: &'a BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dirty: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    binary_sha256: Option<&'a str>,
    wall_s: f64,
    at: &'a str,
    row: serde_json::Value,
}

/// A table being written: its CSV, and the schema file its close writes.
struct Table<R: TableRow> {
    path: PathBuf,
    out: BufWriter<File>,
    _row: PhantomData<R>,
}

impl<R: TableRow + Default> Table<R> {
    fn create(dir: &Path) -> io::Result<Table<R>> {
        let table = <R::Col as Column>::TABLE;
        debug_assert!(!ZSTD.contains(&table), "{table} is declared zstd");
        let path = dir.join(format!("{table}.csv"));
        let mut out = BufWriter::new(File::create(&path)?);
        let names: Vec<&str> = R::default().cells().iter().map(|(c, _)| c.name()).collect();
        writeln!(out, "{}", names.join(","))?;
        Ok(Table {
            path,
            out,
            _row: PhantomData,
        })
    }

    fn write(&mut self, row: &R) -> io::Result<()> {
        for (i, (_, cell)) in row.cells().into_iter().enumerate() {
            if i > 0 {
                self.out.write_all(b",")?;
            }
            cell.write(&mut self.out)?;
        }
        self.out.write_all(b"\n")
    }

    fn close(mut self) -> io::Result<()> {
        self.out.flush()?;
        #[derive(Serialize)]
        struct Col<'a> {
            name: &'a str,
            r#type: &'a str,
        }
        let cols: Vec<Col> = R::default()
            .cells()
            .iter()
            .map(|(c, _)| Col {
                name: c.name(),
                r#type: c.ty().sql(),
            })
            .collect();
        let mut schema = serde_json::to_vec(&BTreeMap::from([("columns", cols)]))?;
        schema.push(b'\n');
        let table = <R::Col as Column>::TABLE;
        std::fs::write(
            self.path.with_file_name(format!("{table}.schema.json")),
            schema,
        )
    }
}

/// A run's directory being written.
pub struct RunWriter {
    dir: PathBuf,
    seconds: Table<SecondRow>,
    stream_seconds: Table<StreamSecondRow>,
    steps: Table<StepRow>,
    viewers: Table<ViewerRow>,
}

impl RunWriter {
    /// Starts the run's tables in `dir`, made if needed.
    pub fn create(dir: &Path) -> io::Result<RunWriter> {
        std::fs::create_dir_all(dir)?;
        Ok(RunWriter {
            dir: dir.to_owned(),
            seconds: Table::create(dir)?,
            stream_seconds: Table::create(dir)?,
            steps: Table::create(dir)?,
            viewers: Table::create(dir)?,
        })
    }

    pub fn second(&mut self, row: &SecondRow) -> io::Result<()> {
        self.seconds.write(row)
    }

    pub fn stream_second(&mut self, row: &StreamSecondRow) -> io::Result<()> {
        self.stream_seconds.write(row)
    }

    pub fn step(&mut self, row: &StepRow) -> io::Result<()> {
        self.steps.write(row)
    }

    pub fn viewer(&mut self, row: &ViewerRow) -> io::Result<()> {
        self.viewers.write(row)
    }

    /// Closes the tables, writing their schemas, and writes `job.json`.
    pub fn finish(self, job: &Job, row: &RunRow) -> io::Result<()> {
        self.seconds.close()?;
        self.stream_seconds.close()?;
        self.steps.close()?;
        self.viewers.close()?;
        let row: serde_json::Value = serde_json::from_str(&row.json())?;
        let json = JobJson {
            k: &job.k,
            sim: SIM,
            test: &job.test,
            cell: &job.cell,
            arm: &job.arm,
            seed: job.seed,
            env: &job.env,
            commit: job.commit.as_deref(),
            dirty: job.dirty,
            binary_sha256: job.binary_sha256.as_deref(),
            wall_s: job.wall_s,
            at: &job.at,
            row,
        };
        let mut out = serde_json::to_vec_pretty(&json)?;
        out.push(b'\n');
        std::fs::write(self.dir.join("job.json"), out)
    }
}

/// `unix_ms` as RFC 3339 in UTC, to the second.
pub fn rfc3339(unix_ms: i64) -> String {
    let secs = unix_ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// fields.toml's columns of `table`, in their order.
    fn declared(table: &str) -> Vec<String> {
        let doc = include_str!("../../strims-wan/fields.toml");
        let prefix = format!("[columns.{table}.");
        doc.lines()
            .filter_map(|l| {
                l.strip_prefix(&prefix)?
                    .strip_suffix(']')
                    .map(str::to_owned)
            })
            .collect()
    }

    fn names<R: TableRow + Default>() -> Vec<String> {
        R::default()
            .cells()
            .iter()
            .map(|(c, _)| c.name().to_owned())
            .collect()
    }

    #[test]
    fn every_declared_column_is_written_in_its_order() {
        assert_eq!(names::<SecondRow>(), declared("relayload_seconds"));
        assert_eq!(
            names::<StreamSecondRow>(),
            declared("relayload_stream_seconds")
        );
        assert_eq!(names::<StepRow>(), declared("relayload_steps"));
        assert_eq!(names::<ViewerRow>(), declared("relayload_viewers"));
    }

    #[test]
    fn a_run_dir_holds_its_tables_schemas_and_job() {
        let dir = std::env::temp_dir().join(format!("relayload-tables-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut w = RunWriter::create(&dir).unwrap();
        w.second(&SecondRow {
            t_s: 0,
            viewers: 3,
            written_bps: Some(1000),
            relay_cpu: Some(0.25),
            ..Default::default()
        })
        .unwrap();
        w.second(&SecondRow {
            t_s: 1,
            viewers: 3,
            ..Default::default()
        })
        .unwrap();
        w.stream_second(&StreamSecondRow {
            stream: 0,
            stream_bps: 62_500,
            weight: Some(2),
            ..Default::default()
        })
        .unwrap();
        w.step(&StepRow {
            step: 0,
            viewers: 3,
            stalled_share: Some(0.0),
            healthy: true,
            ..Default::default()
        })
        .unwrap();
        w.viewer(&ViewerRow {
            viewer: 2,
            counted: true,
            units: 40,
            ..Default::default()
        })
        .unwrap();
        let job = Job {
            k: "rl-test".into(),
            test: "ramp".into(),
            cell: "local".into(),
            arm: "500k:1".into(),
            seed: 1,
            env: BTreeMap::from([("RELAYLOAD_PROFILE".into(), "500k:1".into())]),
            at: rfc3339(0),
            ..Default::default()
        };
        let row = RunRow {
            relay_cpus: 4,
            knee_viewers: Some(3),
            bound: "max_viewers".into(),
            ..Default::default()
        };
        w.finish(&job, &row).unwrap();

        let seconds = std::fs::read_to_string(dir.join("relayload_seconds.csv")).unwrap();
        let lines: Vec<&str> = seconds.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("t_s,step,viewers,viewers_playing,written_bps,"));
        assert!(lines[1].starts_with("0,0,3,0,1000,,,0.25,"), "{}", lines[1]);
        assert_eq!(lines[2].split(',').count(), lines[0].split(',').count());
        let schema: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.join("relayload_steps.schema.json")).unwrap(),
        )
        .unwrap();
        let cols = schema["columns"].as_array().unwrap();
        assert_eq!(cols[0]["name"], "step");
        assert_eq!(cols[0]["type"], "BIGINT");
        assert!(
            cols.iter()
                .any(|c| c["name"] == "stalled_share" && c["type"] == "DOUBLE")
        );
        assert!(
            cols.iter()
                .any(|c| c["name"] == "healthy" && c["type"] == "BOOLEAN")
        );
        let viewers = std::fs::read_to_string(dir.join("relayload_viewers.csv")).unwrap();
        assert_eq!(viewers.lines().nth(1), Some("2,0,0,0,,true,40,0,0,,0"));
        let job: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("job.json")).unwrap()).unwrap();
        assert_eq!(job["sim"], "relayload");
        assert_eq!(job["at"], "1970-01-01T00:00:00Z");
        assert_eq!(job["row"]["knee_viewers"], 3);
        assert!(job["row"]["knee_relay_cpu"].is_null());
        assert_eq!(job["row"]["bound"], "max_viewers");
        assert!(job.get("commit").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rfc3339_reads_civil_time() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_797_292_800_000), "2026-12-15T00:00:00Z");
        assert_eq!(rfc3339(951_782_400_000 + 3_723_000), "2000-02-29T01:02:03Z");
    }

    #[test]
    fn no_relayload_table_is_zstd() {
        for t in [
            "relayload_seconds",
            "relayload_stream_seconds",
            "relayload_steps",
            "relayload_viewers",
        ] {
            assert!(!ZSTD.contains(&t));
        }
        assert_eq!(RelayloadSeconds::TS.name(), "t_s");
    }
}
