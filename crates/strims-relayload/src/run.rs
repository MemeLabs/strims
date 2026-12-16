// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A run: a home and a relay started and set up as fleetd sets a relay up,
//! the profile's viewers ramped step by step, and the run's tables written.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use strims_node::app::PsiMode;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::task::spawn_local;

use crate::home::{self, Home, HomeArgs, Listed};
use crate::profile::{Profile, Share};
use crate::ramp::{
    self, Playback, RampConfig, Read, STARTUP_GRACE_MS, Schedule, Step, StepReading, Stop, Stopper,
    ViewerInput,
};
use crate::relay::{Relay, RelayArgs, RelaySample};
use crate::sample::{self, HostSample, Sampler, Target};
use crate::shard::Shards;
use crate::tables::{
    Job, RunRow, RunWriter, SecondRow, StepRow, StreamSecondRow, ViewerRow, rfc3339,
};
use crate::tls::RunCerts;
use crate::viewer::{self, Phase, ViewerConfig};

/// The profile the home signs up, and the network it owns.
pub const NAME: &str = "relayload";
const PASSWORD: &str = "relayload";
/// The relay's connection bounds: every viewer comes from one source.
pub const MAX_CONNECTIONS: usize = 1 << 16;
/// Viewers joining at once, at most: a relay forwards a bounded number of
/// renewals at a time (strims-network's `MAX_FORWARDS`).
pub const DEFAULT_JOIN_CAP: usize = 4;
/// A viewer's stream window.
pub const DEFAULT_WINDOW_BYTES: usize = 8 * 1024 * 1024;
const SETUP: Duration = Duration::from_secs(120);
const SECOND_MS: i64 = 1000;
/// How long a step's scoring waits for its last second's samples.
const SAMPLE_GRACE_MS: i64 = 750;
/// How long a relay run through `--relay-exec` gets to stop once its input
/// closes.
const REMOTE_STOP: Duration = Duration::from_secs(10);

/// How the relay under test runs.
#[derive(Clone, Debug)]
pub struct RelayLaunch {
    /// Words that run a shell command line on its host, as `ssh HOST`
    /// does; empty runs it here. The relay there stops when their input
    /// closes.
    pub exec: Vec<String>,
    /// Its strims-svc, where it runs.
    pub svc: PathBuf,
    /// Its store, where it runs; `None` puts it in the run directory.
    pub db: Option<PathBuf>,
    /// The directory holding its `tls.crt` and `tls.key`, where it runs.
    pub tls: PathBuf,
    pub api_listen: SocketAddr,
    /// Its API as this host reaches it.
    pub api_url: String,
    /// The address viewers dial.
    pub public: SocketAddr,
    /// The address its public server binds.
    pub bind: SocketAddr,
    /// The command printing its host's samples; `None` samples it here.
    pub sampler: Option<Vec<String>>,
    /// The NIC sampled when it runs here.
    pub iface: Option<String>,
}

/// A run's settings.
#[derive(Clone, Debug)]
pub struct RunConfig {
    pub profile: Profile,
    /// The home's strims-svc.
    pub svc: PathBuf,
    /// Where run directories go.
    pub out: PathBuf,
    /// The directory with the run's `ca.crt`, `tls.crt` and `tls.key`,
    /// made for the relay's address when missing.
    pub tls: PathBuf,
    pub relay: RelayLaunch,
    pub ramp: RampConfig,
    pub shards: usize,
    pub window_bytes: usize,
    pub join_cap: usize,
    /// When the ramp must end, in ms from the run's start: it stops before
    /// a step that would end later.
    pub deadline_ms: Option<i64>,
    pub cell: String,
    /// Settings recorded with the run, named without their `RELAYLOAD_`.
    pub env: BTreeMap<String, String>,
    pub commit: Option<String>,
    pub dirty: Option<bool>,
}

struct ViewerState {
    stream: usize,
    at_ms: i64,
    /// When it was started, past its scheduled `at_ms` while joins were capped.
    spawned_ms: Option<i64>,
    reads: Vec<Read>,
    served_bytes: u64,
    first_read_ms: Option<i64>,
    failed: bool,
}

/// What a run measured of one second, before its stalls are known.
struct Second {
    t_ms: i64,
    loadgen_cpu: Option<f64>,
}

/// Runs `c` to its stop and writes its run directory, which it returns.
pub async fn run(c: RunConfig) -> Result<PathBuf, String> {
    let started = sample::unix_ms();
    let stamp = rfc3339(started).replace([':', '-'], "");
    let dir = c.out.join(format!("{stamp}-s{}", c.ramp.seed));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let ca_pem = ensure_tls(&c.tls, c.relay.public)?;

    let home_api = SocketAddr::from(([127, 0, 0, 1], free_port()?));
    let home_args = HomeArgs {
        db: dir.join("home.redb"),
        api: home_api,
    };
    let mut home_proc = spawn(&[], &c.svc, &home_args.argv(), &dir.join("home.log"))?;
    let home_pid = home_proc.id().ok_or("the home has exited")?;
    let home_url = format!("ws://{home_api}/api");
    let client = retry("the home's API", || crate::relay::api(&home_url, None)).await?;
    let ingress = SocketAddr::from(([127, 0, 0, 1], free_port()?));
    let home = Home::set_up(client, NAME, PASSWORD, &c.profile, ingress).await?;

    let relay_args = RelayArgs {
        db: c.relay.db.clone().unwrap_or_else(|| dir.join("relay.redb")),
        device: format!("relayload.{stamp}"),
        api: c.relay.api_listen,
        public: c.relay.bind,
        cert: c.relay.tls.join("tls.crt"),
        key: c.relay.tls.join("tls.key"),
        public_ip: c.relay.public.ip(),
        public_port: c.relay.public.port(),
        max_connections: MAX_CONNECTIONS,
        max_connections_per_source: MAX_CONNECTIONS,
    };
    let mut relay_proc = spawn(
        &c.relay.exec,
        &c.relay.svc,
        &relay_args.argv(),
        &dir.join("relay.log"),
    )?;
    let outcome = ramp_run(
        &c,
        &dir,
        &home,
        home_pid,
        &relay_args,
        &relay_proc,
        &ca_pem,
        started,
        &stamp,
    )
    .await;
    let grace = (!c.relay.exec.is_empty()).then_some(REMOTE_STOP);
    stop_relay(&mut relay_proc, grace).await;
    let _ = home_proc.kill().await;
    let _ = std::fs::remove_file(&home_args.db);
    if c.relay.db.is_none() {
        let _ = std::fs::remove_file(&relay_args.db);
    }
    outcome.map(|()| dir)
}

#[allow(clippy::too_many_arguments)]
async fn ramp_run(
    c: &RunConfig,
    dir: &Path,
    home: &Home,
    home_pid: u32,
    relay_args: &RelayArgs,
    relay_proc: &Child,
    ca_pem: &[u8],
    started: i64,
    stamp: &str,
) -> Result<(), String> {
    let relay = retry("the relay's API", || Relay::connect(&c.relay.api_url, None)).await?;
    relay
        .pair(NAME, PASSWORD, home.pairing_token().await?)
        .await?;
    home.link_relay(&relay_args.bootstrap_ws_url()).await?;
    for (channel, stream) in home.channels.iter().zip(&c.profile.streams) {
        let (channel, bps) = (channel.clone(), stream.bitrate_bps);
        spawn_local(async move {
            loop {
                if let Err(e) = home::publish(&channel, bps, SETUP).await {
                    tracing::warn!(error = %e, "publishing");
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }
    let listed = listings(home, c.profile.streams.len()).await?;
    let ids: Vec<Vec<u8>> = listed.iter().map(|l| l.swarm_id.clone()).collect();
    relay.assign(&home.network_key, &ids).await?;

    let relay_samples: Rc<RefCell<Vec<RelaySample>>> = Rc::default();
    let mut watch = relay.watch(1000).await?;
    let samples = relay_samples.clone();
    spawn_local(async move {
        let _relay = relay;
        while let Some(Ok(s)) = watch.next().await {
            samples.borrow_mut().push(s);
        }
    });
    let host_samples: Rc<RefCell<Vec<HostSample>>> = Rc::default();
    let sampler = match &c.relay.sampler {
        Some(cmd) => cmd.clone(),
        None => local_sampler(relay_proc, c.relay.iface.as_deref())?,
    };
    let mut sampler_proc = read_samples(&sampler, host_samples.clone(), &dir.join("sampler.log"))?;

    let origin = sample::unix_ms();
    let shards = Shards::start(
        c.shards,
        ViewerConfig {
            bootstrap: format!("https://{}", c.relay.public),
            network_key: home.network_key.clone(),
            ca_pem: ca_pem.to_vec(),
            window_bytes: c.window_bytes,
            psi: PsiMode::Inline,
            origin_ms: origin,
        },
    )?;
    let mut own = Sampler::new(Target::Pid(std::process::id()), None);
    let mut own_home = Sampler::new(Target::Pid(home_pid), None);
    let _ = own.sample(sample::unix_ms());
    let _ = own_home.sample(sample::unix_ms());
    let mut writer = RunWriter::create(dir).map_err(|e| e.to_string())?;
    let streams = c.profile.streams.len();
    let mut viewers: BTreeMap<u32, ViewerState> = BTreeMap::new();
    let mut pending: VecDeque<ramp::Join> = VecDeque::new();
    let mut schedule = Schedule::new(&c.profile, c.ramp);
    let mut stopper = Stopper::default();
    let mut readings: Vec<StepReading> = Vec::new();
    let mut steps: Vec<StepRow> = Vec::new();
    let mut loadgen_cpus = None;
    let stop = loop {
        let Some(step) = schedule.step() else {
            break Stop::MaxViewers;
        };
        if c.deadline_ms
            .is_some_and(|d| origin + step.end_ms + SAMPLE_GRACE_MS > started + d)
        {
            break Stop::Deadline;
        }
        for j in &step.joins {
            viewers.insert(
                j.viewer,
                ViewerState {
                    stream: j.stream,
                    at_ms: j.at_ms,
                    spawned_ms: None,
                    reads: Vec::new(),
                    served_bytes: 0,
                    first_read_ms: None,
                    failed: false,
                },
            );
            pending.push_back(*j);
        }
        pending
            .make_contiguous()
            .sort_by_key(|j| (j.at_ms, j.viewer));
        let mut seconds = Vec::new();
        let mut t = step.start_ms;
        while t < step.end_ms {
            let now = sample::unix_ms() - origin;
            let mut joining = viewers
                .values()
                .filter(|v| {
                    v.spawned_ms.is_some_and(|s| now < s + STARTUP_GRACE_MS)
                        && v.first_read_ms.is_none()
                        && !v.failed
                })
                .count();
            while let Some(j) = pending.front().copied() {
                if j.at_ms >= t + SECOND_MS || joining >= c.join_cap {
                    break;
                }
                pending.pop_front();
                let Some(l) = listed.get(j.stream) else {
                    continue;
                };
                let target = viewer::Target {
                    swarm_uri: l.swarm_uri.clone(),
                    mime_type: l.mime_type.clone(),
                };
                let at = j.at_ms.max(now);
                shards.spawn(j.viewer as usize, j.stream, target, at);
                if let Some(v) = viewers.get_mut(&j.viewer) {
                    v.spawned_ms = Some(at);
                }
                joining += 1;
            }
            sleep_until(origin + t + SECOND_MS).await;
            drain(&shards, &mut viewers).await;
            let at = sample::unix_ms();
            let g = own.sample(at).ok().flatten();
            let h = own_home.sample(at).ok().flatten();
            loadgen_cpus = loadgen_cpus.or(g.as_ref().map(|g| g.cpus));
            seconds.push(Second {
                t_ms: t,
                loadgen_cpu: g
                    .and_then(|g| g.process_cpu)
                    .zip(h.and_then(|h| h.process_cpu))
                    .map(|(a, b)| a + b),
            });
            t += SECOND_MS;
        }
        sleep_until(origin + step.end_ms + SAMPLE_GRACE_MS).await;
        drain(&shards, &mut viewers).await;
        let (row, reading) = finish_step(
            &step,
            &seconds,
            &viewers,
            &listed,
            &c.profile,
            origin,
            &relay_samples.borrow(),
            &host_samples.borrow(),
            &mut writer,
        )?;
        tracing::info!(
            step = step.index,
            viewers = row.viewers,
            healthy = row.healthy,
            written_mbps = row.written_bps.map(|b| b as f64 * 8.0 / 1e6),
            relay_cpu = row.relay_cpu,
            stalled_share = row.stalled_share,
            "step"
        );
        let loadgen = row.loadgen_cpu;
        steps.push(row);
        readings.push(reading);
        if let Some(stop) = stopper.after(reading.healthy, loadgen, loadgen_cpus.unwrap_or(1)) {
            break stop;
        }
    };
    shards.stop().await;
    let _ = sampler_proc.kill().await;

    let relay_cpus = host_samples.borrow().iter().map(|h| h.cpus).next();
    let knee = ramp::knee(&readings).and_then(|k| steps.iter().find(|s| s.step == k.index));
    let row = RunRow {
        relay_cpus: relay_cpus.unwrap_or(0),
        loadgen_cpus: loadgen_cpus.unwrap_or(0),
        profile_streams: streams as u32,
        profile_bps: c.profile.total_bps() / 8,
        knee_viewers: knee.map(|k| k.viewers),
        knee_written_bps: knee.and_then(|k| k.written_bps),
        knee_nic_tx_bps: knee.and_then(|k| k.nic_tx_bps),
        knee_nic_tx_pps: knee.and_then(|k| k.nic_tx_pps),
        knee_relay_cpu: knee.and_then(|k| k.relay_cpu),
        knee_relay_thread_max_cpu: knee.and_then(|k| k.relay_thread_max_cpu),
        bound: ramp::bound(stop, &readings, relay_cpus).into(),
        viewer_served_bytes: viewers.values().map(|v| v.served_bytes).sum(),
    };
    let arm = c.profile.canonical();
    let mut env: BTreeMap<String, String> = c
        .env
        .iter()
        .map(|(k, v)| (format!("RELAYLOAD_{}", k.to_uppercase()), v.clone()))
        .collect();
    env.insert("RELAYLOAD_PROFILE".into(), arm.clone());
    env.insert("RELAYLOAD_START".into(), c.ramp.start.to_string());
    env.insert("RELAYLOAD_STEP_MS".into(), c.ramp.step_ms.to_string());
    env.insert("RELAYLOAD_WINDOW_BYTES".into(), c.window_bytes.to_string());
    env.insert("RELAYLOAD_JOIN_CAP".into(), c.join_cap.to_string());
    if c.ramp.max_viewers != u32::MAX {
        env.insert(
            "RELAYLOAD_MAX_VIEWERS".into(),
            c.ramp.max_viewers.to_string(),
        );
    }
    let job = Job {
        k: key(stamp, &c.cell, &arm, c.ramp.seed),
        test: "ramp".into(),
        cell: c.cell.clone(),
        arm,
        seed: c.ramp.seed,
        env,
        commit: c.commit.clone(),
        dirty: c.dirty,
        binary_sha256: sha256_file(&c.relay.svc).or_else(|| sha256_file(&c.svc)),
        wall_s: (sample::unix_ms() - started) as f64 / 1000.0,
        at: rfc3339(started),
    };
    writer.finish(&job, &row).map_err(|e| e.to_string())?;
    tracing::info!(
        knee_viewers = row.knee_viewers,
        knee_written_mbps = row.knee_written_bps.map(|b| b as f64 * 8.0 / 1e6),
        bound = row.bound,
        "run"
    );
    Ok(())
}

/// Scores `step`, writes its seconds, its viewers and its row, and returns
/// the row with its reading.
#[allow(clippy::too_many_arguments)]
fn finish_step(
    step: &Step,
    seconds: &[Second],
    viewers: &BTreeMap<u32, ViewerState>,
    listed: &[Listed],
    profile: &Profile,
    origin: i64,
    relay: &[RelaySample],
    host: &[HostSample],
    writer: &mut RunWriter,
) -> Result<(StepRow, StepReading), String> {
    let io = |e: std::io::Error| e.to_string();
    let streams = profile.streams.len();
    let spawned: Vec<(&u32, &ViewerState)> = viewers
        .iter()
        .filter(|(_, v)| v.spawned_ms.is_some())
        .collect();
    let playbacks: Vec<Playback> = spawned
        .iter()
        .map(|(_, v)| Playback::of(&v.reads))
        .collect();
    let mut written = Vec::new();
    let mut nic = Vec::new();
    let mut cpu = Vec::new();
    let mut steal = Vec::new();
    let mut loadgen = Vec::new();
    for s in seconds {
        let (from, to) = (s.t_ms, s.t_ms + SECOND_MS);
        let r = relay_second(relay, origin, from, to, listed);
        let h = host_second(host, origin + to);
        let mut tallies = vec![Tally::default(); streams];
        for ((_, v), pb) in spawned.iter().zip(&playbacks) {
            let Some(t) = tallies.get_mut(v.stream) else {
                continue;
            };
            t.started += u32::from(v.spawned_ms.is_some_and(|at| at < to));
            let reads = reads_in(&v.reads, from, to);
            t.playing += u32::from(!reads.is_empty());
            t.lags.extend(reads.iter().map(|r| r.lag_ms));
            let due = v.spawned_ms.unwrap_or(v.at_ms) + STARTUP_GRACE_MS;
            t.stalled += u32::from(pb.stalled_ms(due, from, to) > 0);
        }
        let mut lags: Vec<i64> = tallies
            .iter()
            .flat_map(|t| t.lags.iter().copied())
            .collect();
        let row = SecondRow {
            t_s: from / SECOND_MS,
            step: step.index,
            viewers: tallies.iter().map(|t| t.started).sum(),
            viewers_playing: tallies.iter().map(|t| t.playing).sum(),
            written_bps: r.as_ref().map(|r| r.written_bps),
            nic_tx_bps: h.and_then(|h| h.nic_tx_bps).map(|b| b.round() as i64),
            nic_tx_pps: h.and_then(|h| h.nic_tx_pps).map(|p| p.round() as i64),
            relay_cpu: h.and_then(|h| h.process_cpu),
            relay_thread_max_cpu: h.and_then(|h| h.thread_max_cpu),
            host_cpu: h.map(|h| h.host_cpu),
            host_steal_cpu: h.map(|h| h.host_steal_cpu),
            links: r.as_ref().map(|r| r.links),
            transmit_pending_bytes: r.as_ref().map(|r| r.transmit_pending_bytes),
            queue_dropped: r.as_ref().map(|r| r.queue_dropped),
            sheds_sent: r.as_ref().map(|r| r.sheds_sent),
            stale_drops: r.as_ref().map(|r| r.stale_drops),
            memory_bytes: r.as_ref().and_then(|r| r.memory_bytes),
            loadgen_cpu: s.loadgen_cpu,
            lag_p50_ms: quantile(&mut lags, 0.5),
            lag_p99_ms: quantile(&mut lags, 0.99),
            stalled_viewers: tallies.iter().map(|t| t.stalled).sum(),
        };
        if step.window.start_ms <= from && to <= step.window.end_ms {
            written.push(row.written_bps.map(|b| b as f64));
            nic.push((row.nic_tx_bps, row.nic_tx_pps));
            cpu.push((row.relay_cpu, row.relay_thread_max_cpu));
            steal.push(row.host_steal_cpu);
            loadgen.push(row.loadgen_cpu);
        }
        writer.second(&row).map_err(io)?;
        for (i, (stream, t)) in profile.streams.iter().zip(&mut tallies).enumerate() {
            let (weight, fixed_viewers) = match stream.share {
                Share::Weight(w) => (Some(i64::from(w)), None),
                Share::Fixed(n) => (None, Some(i64::from(n))),
            };
            let swarm = r.as_ref().and_then(|r| r.swarms.get(i).copied().flatten());
            writer
                .stream_second(&StreamSecondRow {
                    stream: i as u32,
                    t_s: from / SECOND_MS,
                    stream_bps: (stream.bitrate_bps / 8) as i64,
                    weight,
                    fixed_viewers,
                    viewers: t.started,
                    viewers_playing: t.playing,
                    upload_bps: swarm.map(|s| s.0),
                    sheds_sent: swarm.map(|s| s.1),
                    stale_drops: swarm.map(|s| s.2),
                    lag_p50_ms: quantile(&mut t.lags, 0.5),
                    lag_p99_ms: quantile(&mut t.lags, 0.99),
                    stalled_viewers: t.stalled,
                })
                .map_err(io)?;
        }
    }

    let inputs: Vec<ViewerInput> = spawned
        .iter()
        .zip(&playbacks)
        .map(|((_, v), pb)| ViewerInput {
            stream: v.stream,
            joined_ms: v.spawned_ms.unwrap_or(v.at_ms),
            reads: &v.reads,
            playback: pb,
        })
        .collect();
    let (score, scores) = ramp::score_step(&inputs, streams, step.window);
    for ((id, v), s) in spawned.iter().zip(&scores) {
        let joined = v.spawned_ms.unwrap_or(v.at_ms);
        writer
            .viewer(&ViewerRow {
                viewer: **id,
                step: step.index,
                stream: v.stream as u32,
                joined_ms: joined,
                startup_ms: v
                    .first_read_ms
                    .filter(|&f| f < step.end_ms)
                    .map(|f| f - joined),
                counted: s.counted,
                units: s.units,
                late_units: s.late_units,
                stall_ms: s.stall_ms,
                lag_p99_ms: s.lag_p99_ms,
                served_bytes: v.served_bytes,
            })
            .map_err(io)?;
    }
    let worst = score
        .worst_stream
        .and_then(|w| score.streams.get(w).map(|d| (w, d)));
    let row = StepRow {
        step: step.index,
        viewers: u32::try_from(spawned.len()).unwrap_or(u32::MAX),
        window_start_s: step.window.start_ms / SECOND_MS,
        window_end_s: step.window.end_ms / SECOND_MS,
        written_bps: ramp::mean(written).map(|b| b.round() as i64),
        nic_tx_bps: ramp::mean(nic.iter().map(|n| n.0.map(|b| b as f64))).map(|b| b.round() as i64),
        nic_tx_pps: ramp::mean(nic.iter().map(|n| n.1.map(|p| p as f64))).map(|p| p.round() as i64),
        relay_cpu: ramp::mean(cpu.iter().map(|c| c.0)),
        relay_thread_max_cpu: ramp::mean(cpu.iter().map(|c| c.1)),
        host_steal_cpu: ramp::mean(steal),
        loadgen_cpu: ramp::mean(loadgen),
        lag_p50_ms: score.pooled.lag_p50_ms,
        lag_p99_ms: score.pooled.lag_p99_ms,
        stalled_share: score.pooled.stalled_share(),
        late_share: score.pooled.late_share(),
        worst_stream: worst.map(|(w, _)| w as i64),
        worst_stream_stalled_share: worst.and_then(|(_, d)| d.stalled_share()),
        worst_stream_late_share: worst.and_then(|(_, d)| d.late_share()),
        healthy: score.healthy,
    };
    writer.step(&row).map_err(io)?;
    let reading = StepReading {
        index: step.index,
        healthy: row.healthy,
        relay_cpu: row.relay_cpu,
        relay_thread_max_cpu: row.relay_thread_max_cpu,
    };
    Ok((row, reading))
}

/// A stream's viewers in one second.
#[derive(Clone, Default)]
struct Tally {
    started: u32,
    playing: u32,
    stalled: u32,
    lags: Vec<i64>,
}

/// The relay's metrics over one second: its counters' rates per second
/// between the last snapshot by `from` and the last one by `to`, and its
/// state at `to`.
struct RelaySecond {
    written_bps: i64,
    links: i64,
    transmit_pending_bytes: i64,
    queue_dropped: i64,
    sheds_sent: i64,
    stale_drops: i64,
    memory_bytes: Option<i64>,
    /// By the profile's stream: upload bytes/s, sheds sent and stale drops.
    swarms: Vec<Option<(i64, i64, i64)>>,
}

fn relay_second(
    samples: &[RelaySample],
    origin: i64,
    from: i64,
    to: i64,
    listed: &[Listed],
) -> Option<RelaySecond> {
    let at = |s: &RelaySample| s.time_ns / 1_000_000 - origin;
    let end = samples.iter().rev().find(|s| at(s) <= to && at(s) > from)?;
    let begin = samples
        .iter()
        .rev()
        .find(|s| at(s) < at(end) && at(s) <= from)?;
    let dt = (at(end) - at(begin)).max(1) as f64 / 1000.0;
    let rate = |a: u64, b: u64| (b.saturating_sub(a) as f64 / dt).round() as i64;
    let swarms = listed
        .iter()
        .map(|l| {
            let a = begin.swarms.iter().find(|s| s.id == l.swarm_id)?;
            let b = end.swarms.iter().find(|s| s.id == l.swarm_id)?;
            Some((
                rate(a.upload_bytes, b.upload_bytes),
                rate(a.sheds_sent, b.sheds_sent),
                rate(a.stale_drops, b.stale_drops),
            ))
        })
        .collect();
    let sum = |s: &RelaySample, f: fn(&crate::relay::SwarmSample) -> u64| -> u64 {
        s.swarms.iter().map(f).sum()
    };
    let was: BTreeMap<&[u8], u64> = begin
        .queue_dropped
        .iter()
        .map(|(id, d)| (id.as_slice(), *d))
        .collect();
    let dropped: u64 = end
        .queue_dropped
        .iter()
        .map(|(id, d)| d.saturating_sub(was.get(id.as_slice()).copied().unwrap_or(0)))
        .sum();
    Some(RelaySecond {
        written_bps: rate(begin.written_bytes, end.written_bytes),
        links: end.links as i64,
        transmit_pending_bytes: end.transmit_pending_bytes as i64,
        queue_dropped: rate(0, dropped),
        sheds_sent: rate(sum(begin, |s| s.sheds_sent), sum(end, |s| s.sheds_sent)),
        stale_drops: rate(sum(begin, |s| s.stale_drops), sum(end, |s| s.stale_drops)),
        memory_bytes: end.memory_bytes.map(|m| m as i64),
        swarms,
    })
}

/// The host sample whose interval ends nearest `end_ms`, within 600 ms.
fn host_second(samples: &[HostSample], end_ms: i64) -> Option<&HostSample> {
    samples
        .iter()
        .filter(|h| (h.t_unix_ms - end_ms).abs() <= 600)
        .min_by_key(|h| (h.t_unix_ms - end_ms).abs())
}

/// `reads`' reads at `from..to`; `reads` is in read order.
fn reads_in(reads: &[Read], from: i64, to: i64) -> &[Read] {
    let a = reads.partition_point(|r| r.t_ms < from);
    let b = reads.partition_point(|r| r.t_ms < to);
    reads.get(a..b).unwrap_or(&[])
}

/// The `q` quantile of `values` (nearest rank); `None` when empty.
fn quantile(values: &mut [i64], q: f64) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let rank = ((q * values.len() as f64).ceil() as usize).clamp(1, values.len());
    values.get(rank - 1).copied()
}

async fn drain(shards: &Shards, viewers: &mut BTreeMap<u32, ViewerState>) {
    for r in shards.drain().await {
        let Some(v) = u32::try_from(r.viewer)
            .ok()
            .and_then(|id| viewers.get_mut(&id))
        else {
            continue;
        };
        v.reads.extend(r.reads);
        v.served_bytes = r.served_bytes;
        v.first_read_ms = r.first_read_ms.or(v.first_read_ms);
        if let Phase::Failed(e) = &r.phase {
            if !v.failed {
                tracing::warn!(viewer = r.viewer, error = %e, "viewer failed");
            }
            v.failed = true;
        }
    }
}

/// The streams' listings at the home, in the profile's order.
async fn listings(home: &Home, streams: usize) -> Result<Vec<Listed>, String> {
    let deadline = tokio::time::Instant::now() + SETUP;
    loop {
        if let Ok(mut l) = home.listed().await
            && l.len() == streams
        {
            l.sort_by_key(|l| l.stream);
            return Ok(l);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("the home never listed every stream".into());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// `f`'s first success within [`SETUP`], tried every 500 ms.
async fn retry<T, F, Fut>(what: &str, mut f: F) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    let deadline = tokio::time::Instant::now() + SETUP;
    loop {
        match f().await {
            Ok(v) => return Ok(v),
            Err(e) if tokio::time::Instant::now() >= deadline => {
                return Err(format!("{what}: {e}"));
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
}

async fn sleep_until(unix_ms: i64) {
    let wait = unix_ms - sample::unix_ms();
    if wait > 0 {
        tokio::time::sleep(Duration::from_millis(wait as u64)).await;
    }
}

/// Starts `svc` with `args`, its output to `log`: here, or through
/// `exec`'s words in a shell command line that stops it when its input
/// closes.
fn spawn(exec: &[String], svc: &Path, args: &[String], log: &Path) -> Result<Child, String> {
    let out = std::fs::File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut words: Vec<String> = exec.to_vec();
    let svc = svc.display().to_string();
    let stdin = if exec.is_empty() {
        words.push(svc);
        words.extend(args.iter().cloned());
        Stdio::null()
    } else {
        words.push(remote_line(&svc, args));
        Stdio::piped()
    };
    let (program, rest) = words.split_first().ok_or("no command")?;
    Command::new(program)
        .args(rest)
        .stdin(stdin)
        .stdout(out)
        .stderr(err)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("starting {program}: {e}"))
}

/// A shell command line running `svc` with `args` until its input closes.
fn remote_line(svc: &str, args: &[String]) -> String {
    let words: Vec<String> = std::iter::once(svc)
        .chain(args.iter().map(String::as_str))
        .map(quote)
        .collect();
    format!(
        "{} & p=$!; cat >/dev/null; kill $p; wait $p",
        words.join(" ")
    )
}

/// Stops the relay: one run through `--relay-exec` by closing its input,
/// killed if it outlasts `grace`; without one, at once.
async fn stop_relay(relay: &mut Child, grace: Option<Duration>) {
    drop(relay.stdin.take());
    if let Some(g) = grace
        && tokio::time::timeout(g, relay.wait()).await.is_ok()
    {
        return;
    }
    let _ = relay.kill().await;
}

/// `s` quoted for a POSIX shell.
pub fn quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:,@".contains(&b))
    {
        return s.into();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// This binary's `sample` of the relay process it started.
fn local_sampler(relay: &Child, iface: Option<&str>) -> Result<Vec<String>, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let pid = relay.id().ok_or("the relay has exited")?;
    let mut cmd = vec![
        exe.display().to_string(),
        "sample".into(),
        "--pid".into(),
        pid.to_string(),
    ];
    if let Some(i) = iface {
        cmd.extend(["--iface".into(), i.into()]);
    }
    Ok(cmd)
}

/// Starts `cmd` and collects the [`HostSample`] lines it prints.
fn read_samples(
    cmd: &[String],
    into: Rc<RefCell<Vec<HostSample>>>,
    log: &Path,
) -> Result<Child, String> {
    let err = std::fs::File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let (program, rest) = cmd.split_first().ok_or("no sampler command")?;
    let mut child = Command::new(program)
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(err)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("starting the sampler {program}: {e}"))?;
    let stdout = child.stdout.take().ok_or("the sampler's output")?;
    spawn_local(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            match serde_json::from_str::<HostSample>(&line) {
                Ok(s) => into.borrow_mut().push(s),
                Err(e) => tracing::warn!(error = %e, "a sampler line"),
            }
        }
    });
    Ok(child)
}

/// The run's CA PEM from `dir`, which gets a CA and a certificate for
/// `public`'s address when it has none.
fn ensure_tls(dir: &Path, public: SocketAddr) -> Result<Vec<u8>, String> {
    let ca = dir.join("ca.crt");
    if !ca.exists() {
        RunCerts::new(&[public.ip().to_string()])
            .map_err(|e| e.to_string())?
            .write(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::read(&ca).map_err(|e| format!("{}: {e}", ca.display()))
}

/// A free TCP port on the loopback.
pub fn free_port() -> Result<u16, String> {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| e.to_string())
}

fn key(stamp: &str, cell: &str, arm: &str, seed: u64) -> String {
    let digest = Sha256::digest(format!("{stamp}\n{cell}\n{arm}\n{seed}").as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("relayload-{hex}")
}

fn sha256_file(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(
        Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn quoting_keeps_plain_words_and_quotes_the_rest() {
        assert_eq!(quote("--db"), "--db");
        assert_eq!(quote("public=a:443,cert=/a/b"), "public=a:443,cert=/a/b");
        assert_eq!(quote("[::]:443"), "'[::]:443'");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn a_remote_line_runs_the_relay_until_its_input_closes() {
        let args = ["--api".to_string(), "x y".to_string()];
        assert_eq!(
            remote_line("/opt/strims-svc", &args),
            "/opt/strims-svc --api 'x y' & p=$!; cat >/dev/null; kill $p; wait $p"
        );
    }

    /// Through a shell as an ssh runs it, the relay ends with its input:
    /// the shell exits by itself only once the relay has.
    #[tokio::test(flavor = "current_thread")]
    async fn closing_a_remote_relays_input_stops_it() {
        use std::os::unix::process::ExitStatusExt;
        let dir = std::env::temp_dir().join(format!("relayload-stop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exec = ["sh".to_string(), "-c".to_string()];
        let mut relay = spawn(
            &exec,
            Path::new("sleep"),
            &["3600".to_string()],
            &dir.join("relay.log"),
        )
        .unwrap();
        stop_relay(&mut relay, Some(Duration::from_secs(3600))).await;
        let status = relay.try_wait().unwrap().unwrap();
        assert_eq!(status.signal(), None, "{status:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quantiles_are_nearest_rank() {
        let mut v = vec![5, 1, 4, 2, 3];
        assert_eq!(quantile(&mut v, 0.5), Some(3));
        assert_eq!(quantile(&mut v, 0.99), Some(5));
        assert_eq!(quantile(&mut [], 0.5), None);
    }

    #[test]
    fn reads_in_takes_a_seconds_reads() {
        let r = |t| Read {
            t_ms: t,
            seq: t as u64,
            lag_ms: 0,
        };
        let reads = [r(10), r(999), r(1000), r(1500), r(2000)];
        assert_eq!(reads_in(&reads, 1000, 2000).len(), 2);
        assert_eq!(reads_in(&reads, 0, 1000).len(), 2);
        assert!(reads_in(&reads, 3000, 4000).is_empty());
    }
}
