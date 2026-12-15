// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The host readings: a process's CPU by thread, the host's CPU and a NIC's
//! transmit counters, read from `/proc` and `/sys` as rates over each
//! interval.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The process a sampler reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Pid(u32),
    /// The lowest pid whose `comm` is this name, found again whenever the
    /// last one found is gone.
    Name(String),
}

/// A host's readings over an interval: one JSON line of the `sample`
/// subcommand. The process's fields are `None` while it doesn't exist and
/// for the first interval it does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostSample {
    /// The interval's end, in Unix ms.
    pub t_unix_ms: i64,
    /// The host's online CPUs.
    pub cpus: u32,
    /// The process's CPU, all its threads, in cores.
    pub process_cpu: Option<f64>,
    /// The process's busiest thread's CPU, in cores.
    pub thread_max_cpu: Option<f64>,
    /// The host's busy CPU, every process's and the kernel's, steal aside,
    /// in cores.
    pub host_cpu: f64,
    /// The CPU the hypervisor took from the host, in cores.
    pub host_steal_cpu: f64,
    /// The NIC's transmitted bytes per second; `None` without the NIC.
    pub nic_tx_bps: Option<f64>,
    /// The NIC's transmitted packets per second; `None` without the NIC.
    pub nic_tx_pps: Option<f64>,
}

/// `/proc/stat`'s aggregate CPU ticks and its online CPUs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTicks {
    pub total: u64,
    pub busy: u64,
    pub steal: u64,
    pub cpus: u32,
}

/// `/proc/stat`'s text, read: `None` without its `cpu` line.
pub fn parse_stat(text: &str) -> Option<CpuTicks> {
    let mut out = None;
    let mut cpus = 0;
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("cpu") => {
                let v: Vec<u64> = words.map(|w| w.parse().unwrap_or(0)).collect();
                let at = |i: usize| v.get(i).copied().unwrap_or(0);
                // user nice system idle iowait irq softirq steal; guest and
                // guest_nice are inside user and nice already.
                let (idle, iowait, steal) = (at(3), at(4), at(7));
                let total: u64 = v.iter().take(8).sum();
                out = Some(CpuTicks {
                    total,
                    busy: total.saturating_sub(idle + iowait + steal),
                    steal,
                    cpus: 0,
                });
            }
            Some(w) if w.starts_with("cpu") => cpus += 1,
            _ => {}
        }
    }
    out.map(|t| CpuTicks { cpus, ..t })
}

/// A task's `stat` text read: its user and system ticks.
pub fn parse_task_stat(text: &str) -> Option<u64> {
    // comm, in parentheses, may hold spaces and parentheses: the fields
    // after its last ')' start at state (field 3).
    let rest = &text.get(text.rfind(')')? + 1..)?;
    let mut fields = rest.split_whitespace().skip(11);
    let utime: u64 = fields.next()?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    Some(utime + stime)
}

/// `/proc/net/route`'s text read: the interface of its default route.
pub fn parse_default_iface(text: &str) -> Option<String> {
    text.lines().skip(1).find_map(|line| {
        let mut w = line.split_whitespace();
        let iface = w.next()?;
        (w.next()? == "00000000").then(|| iface.to_owned())
    })
}

/// One reading of the counters a sample takes the difference of.
#[derive(Clone, Debug, Default)]
struct Snapshot {
    t_unix_ms: i64,
    cpu: CpuTicks,
    pid: Option<u32>,
    threads: BTreeMap<u32, u64>,
    tx: Option<(u64, u64)>,
}

/// Reads a host's counters, under `root` (`/` by default), and gives its
/// rates over each interval.
#[derive(Debug)]
pub struct Sampler {
    root: PathBuf,
    target: Target,
    iface: Option<String>,
    pid: Option<u32>,
    prev: Option<Snapshot>,
}

impl Sampler {
    /// A sampler of `target` and NIC `iface` (the default route's when
    /// `None`).
    pub fn new(target: Target, iface: Option<String>) -> Sampler {
        Sampler::with_root("/", target, iface)
    }

    /// A sampler reading `root`'s `proc` and `sys`.
    pub fn with_root(root: impl Into<PathBuf>, target: Target, iface: Option<String>) -> Sampler {
        Sampler {
            root: root.into(),
            target,
            iface,
            pid: None,
            prev: None,
        }
    }

    /// Reads the counters at `t_unix_ms`: the sample of the interval since
    /// the last read, `None` at the first.
    pub fn sample(&mut self, t_unix_ms: i64) -> io::Result<Option<HostSample>> {
        let cpu = parse_stat(&std::fs::read_to_string(self.root.join("proc/stat"))?)
            .ok_or_else(|| io::Error::other("/proc/stat has no cpu line"))?;
        let pid = self.pid();
        let threads = pid.and_then(|p| self.threads(p)).unwrap_or_default();
        let pid = pid.filter(|_| !threads.is_empty());
        if pid.is_none() {
            self.pid = None;
        }
        let tx = self.tx();
        let now = Snapshot {
            t_unix_ms,
            cpu,
            pid,
            threads,
            tx,
        };
        let out = self.prev.as_ref().map(|prev| rates(prev, &now));
        self.prev = Some(now);
        Ok(out)
    }

    /// The target's pid, found again by name when the last is gone.
    fn pid(&mut self) -> Option<u32> {
        match &self.target {
            Target::Pid(p) => Some(*p),
            Target::Name(name) => {
                if let Some(p) = self
                    .pid
                    .filter(|p| self.comm(*p).as_deref() == Some(name.as_str()))
                {
                    return Some(p);
                }
                let mut pids: Vec<u32> = std::fs::read_dir(self.root.join("proc"))
                    .ok()?
                    .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
                    .collect();
                pids.sort_unstable();
                self.pid = pids
                    .into_iter()
                    .find(|p| self.comm(*p).as_deref() == Some(name.as_str()));
                self.pid
            }
        }
    }

    fn comm(&self, pid: u32) -> Option<String> {
        let comm = std::fs::read_to_string(self.root.join(format!("proc/{pid}/comm"))).ok()?;
        Some(comm.trim_end().to_owned())
    }

    /// Each thread's ticks; `None` where the process is gone.
    fn threads(&self, pid: u32) -> Option<BTreeMap<u32, u64>> {
        let dir = self.root.join(format!("proc/{pid}/task"));
        let mut out = BTreeMap::new();
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            let Some(tid) = e.file_name().to_str().and_then(|s| s.parse().ok()) else {
                continue;
            };
            if let Some(ticks) = std::fs::read_to_string(e.path().join("stat"))
                .ok()
                .as_deref()
                .and_then(parse_task_stat)
            {
                out.insert(tid, ticks);
            }
        }
        Some(out)
    }

    fn tx(&mut self) -> Option<(u64, u64)> {
        if self.iface.is_none() {
            self.iface = std::fs::read_to_string(self.root.join("proc/net/route"))
                .ok()
                .as_deref()
                .and_then(parse_default_iface);
        }
        let dir = self
            .root
            .join("sys/class/net")
            .join(self.iface.as_deref()?)
            .join("statistics");
        let read = |f: &str| -> Option<u64> {
            std::fs::read_to_string(dir.join(f))
                .ok()?
                .trim()
                .parse()
                .ok()
        };
        Some((read("tx_bytes")?, read("tx_packets")?))
    }

    /// The NIC the sampler reads, once known.
    pub fn iface(&self) -> Option<&str> {
        self.iface.as_deref()
    }
}

/// The rates from `prev` to `now`. CPU time is in cores: ticks over the
/// interval's ticks per CPU, which `/proc/stat`'s totals give.
fn rates(prev: &Snapshot, now: &Snapshot) -> HostSample {
    let cpus = now.cpu.cpus.max(1);
    let per_cpu = now.cpu.total.saturating_sub(prev.cpu.total) as f64 / f64::from(cpus);
    let cores = |ticks: u64| {
        if per_cpu > 0.0 {
            ticks as f64 / per_cpu
        } else {
            0.0
        }
    };
    let (process_cpu, thread_max_cpu) = match (prev.pid, now.pid) {
        (Some(a), Some(b)) if a == b => {
            let deltas: Vec<u64> = now
                .threads
                .iter()
                .map(|(tid, t)| t.saturating_sub(prev.threads.get(tid).copied().unwrap_or(0)))
                .collect();
            (
                Some(cores(deltas.iter().sum())),
                Some(cores(deltas.iter().copied().max().unwrap_or(0))),
            )
        }
        _ => (None, None),
    };
    let secs = (now.t_unix_ms - prev.t_unix_ms) as f64 / 1000.0;
    let (nic_tx_bps, nic_tx_pps) = match (prev.tx, now.tx) {
        (Some((b0, p0)), Some((b1, p1))) if secs > 0.0 => (
            Some(b1.saturating_sub(b0) as f64 / secs),
            Some(p1.saturating_sub(p0) as f64 / secs),
        ),
        _ => (None, None),
    };
    HostSample {
        t_unix_ms: now.t_unix_ms,
        cpus,
        process_cpu,
        thread_max_cpu,
        host_cpu: cores(now.cpu.busy.saturating_sub(prev.cpu.busy)),
        host_steal_cpu: cores(now.cpu.steal.saturating_sub(prev.cpu.steal)),
        nic_tx_bps,
        nic_tx_pps,
    }
}

/// The wall clock, in Unix ms.
// The sampler stamps host readings, which only the wall clock joins with
// the load generator's.
#[allow(clippy::disallowed_methods)]
pub fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Samples `target` and `iface` every `interval`, a JSON line of each
/// [`HostSample`] to `out`, until a write fails.
pub async fn run(
    target: Target,
    iface: Option<String>,
    interval: Duration,
    out: &mut impl Write,
) -> io::Result<()> {
    let mut sampler = Sampler::new(target, iface);
    let mut tick = tokio::time::interval(interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if let Some(s) = sampler.sample(unix_ms())? {
            serde_json::to_writer(&mut *out, &s)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
}

/// A file under `root` for tests: written with its directories.
#[cfg(test)]
fn put(root: &std::path::Path, path: &str, text: &str) {
    let p = root.join(path);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    std::fs::write(p, text).ok();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::float_cmp)]
mod tests {
    use super::*;

    const STAT: &str = "cpu  100 0 50 800 20 5 5 20 0 0\ncpu0 50 0 25 400 10 2 3 10 0 0\ncpu1 50 0 25 400 10 3 2 10 0 0\nintr 1 2\n";

    fn task(comm: &str, ticks: (u64, u64)) -> String {
        format!(
            "42 ({comm}) S 1 42 42 0 -1 4194560 100 0 0 0 {} {} 0 0 20 0 3 0 100 0 0",
            ticks.0, ticks.1
        )
    }

    #[test]
    fn proc_stat_reads_busy_and_steal_ticks_and_cpus() {
        let t = parse_stat(STAT).unwrap();
        assert_eq!(
            t,
            CpuTicks {
                total: 1000,
                busy: 160,
                steal: 20,
                cpus: 2
            }
        );
        assert_eq!(parse_stat("intr 1\n"), None);
    }

    #[test]
    fn a_tasks_ticks_read_past_a_comm_of_spaces_and_parentheses() {
        assert_eq!(parse_task_stat(&task("strims-svc", (70, 30))), Some(100));
        assert_eq!(parse_task_stat(&task("a) (b", (1, 2))), Some(3));
        assert_eq!(parse_task_stat("42 (x) S"), None);
    }

    #[test]
    fn the_default_route_names_the_nic() {
        let route =
            "Iface\tDestination\tGateway\nlo\t0000007F\t00000000\neth0\t00000000\t0101A8C0\n";
        assert_eq!(parse_default_iface(route).as_deref(), Some("eth0"));
    }

    #[test]
    fn a_sampler_gives_rates_and_waits_for_its_process() {
        let root = std::env::temp_dir().join(format!("relayload-sample-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        put(&root, "proc/stat", STAT);
        put(
            &root,
            "proc/net/route",
            "Iface\tDestination\neth0\t00000000\n",
        );
        put(&root, "sys/class/net/eth0/statistics/tx_bytes", "1000\n");
        put(&root, "sys/class/net/eth0/statistics/tx_packets", "10\n");
        let mut s = Sampler::with_root(&root, Target::Name("strims-svc".into()), None);
        assert_eq!(s.sample(0).unwrap(), None);

        // No process yet: host readings alone.
        put(
            &root,
            "proc/stat",
            "cpu  200 0 50 980 20 5 5 40 0 0\ncpu0 1\ncpu1 1\n",
        );
        put(&root, "sys/class/net/eth0/statistics/tx_bytes", "3000\n");
        put(&root, "sys/class/net/eth0/statistics/tx_packets", "30\n");
        let a = s.sample(1000).unwrap().unwrap();
        assert_eq!(s.iface(), Some("eth0"));
        assert_eq!((a.cpus, a.process_cpu, a.thread_max_cpu), (2, None, None));
        // 300 ticks over 2 CPUs: 150 a CPU; 100 busy and 20 steal.
        assert!((a.host_cpu - 100.0 / 150.0).abs() < 1e-9, "{a:?}");
        assert!((a.host_steal_cpu - 20.0 / 150.0).abs() < 1e-9);
        assert_eq!((a.nic_tx_bps, a.nic_tx_pps), (Some(2000.0), Some(20.0)));

        // The process appears: its first interval has no baseline.
        put(&root, "proc/7/comm", "strims-svc\n");
        put(&root, "proc/7/task/7/stat", &task("strims-svc", (10, 0)));
        put(&root, "proc/7/task/8/stat", &task("psi", (5, 0)));
        put(
            &root,
            "proc/stat",
            "cpu  400 0 50 1080 20 5 5 40 0 0\ncpu0 1\ncpu1 1\n",
        );
        assert_eq!(s.sample(2000).unwrap().unwrap().process_cpu, None);

        put(&root, "proc/7/task/7/stat", &task("strims-svc", (100, 50)));
        put(&root, "proc/7/task/8/stat", &task("psi", (35, 0)));
        put(
            &root,
            "proc/stat",
            "cpu  600 0 50 1180 20 5 5 40 0 0\ncpu0 1\ncpu1 1\n",
        );
        let c = s.sample(3000).unwrap().unwrap();
        // 300 ticks: 150 a CPU. The main thread 140, the other 30.
        assert!(
            (c.process_cpu.unwrap() - 170.0 / 150.0).abs() < 1e-9,
            "{c:?}"
        );
        assert!((c.thread_max_cpu.unwrap() - 140.0 / 150.0).abs() < 1e-9);

        // Gone, and back under another pid.
        std::fs::remove_dir_all(root.join("proc/7")).unwrap();
        assert_eq!(s.sample(4000).unwrap().unwrap().process_cpu, None);
        put(&root, "proc/9/comm", "strims-svc\n");
        put(&root, "proc/9/task/9/stat", &task("strims-svc", (1, 0)));
        assert_eq!(s.sample(5000).unwrap().unwrap().process_cpu, None);
        put(&root, "proc/9/task/9/stat", &task("strims-svc", (31, 0)));
        put(
            &root,
            "proc/stat",
            "cpu  900 0 50 1180 20 5 5 40 0 0\ncpu0 1\ncpu1 1\n",
        );
        let d = s.sample(6000).unwrap().unwrap();
        assert!(
            (d.process_cpu.unwrap() - 30.0 / 150.0).abs() < 1e-9,
            "{d:?}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn samples_are_json_lines() {
        let s = HostSample {
            t_unix_ms: 5,
            cpus: 4,
            process_cpu: None,
            thread_max_cpu: Some(0.5),
            host_cpu: 1.0,
            host_steal_cpu: 0.0,
            nic_tx_bps: None,
            nic_tx_pps: Some(3.0),
        };
        let line = serde_json::to_string(&s).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<HostSample>(&line).unwrap(), s);
    }
}
