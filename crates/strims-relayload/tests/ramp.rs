// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A relay's swarms carry a two-stream profile's viewers: a home and a
//! relay in this process, the relay paired and assigned the home's
//! streams as fleetd assigns them, and viewers joining from the relay's
//! invitations over `wss://`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::cell::RefCell;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration as StdDuration;

use futures_util::StreamExt;
use strims_node::app::PsiMode;
use strims_node::{Clock, SystemClock};
use strims_relayload::home::{self, Home, Listed};
use strims_relayload::profile::{Profile, Share, Stream};
use strims_relayload::relay::{self, Relay, RelaySample};
use strims_relayload::shard::Shards;
use strims_relayload::viewer::{Phase, Target, ViewerConfig};
use strims_svc::{BootstrapConfig, Config, Db, ServerConfig, Service, Svc, TlsConfig};
use tokio::task::{LocalSet, spawn_local};

const NAME: &str = "relayload";
const PASSWORD: &str = "pw";
const STEP: StdDuration = StdDuration::from_secs(90);

fn run<F: Future<Output = ()>>(f: F) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(LocalSet::new().run_until(f));
}

/// Polls `f` every 250 ms until it returns `Some`, for at most `limit`.
async fn eventually<T, Fut: Future<Output = Option<T>>>(
    what: &str,
    limit: StdDuration,
    mut f: impl FnMut() -> Fut,
) -> T {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        if let Some(v) = f().await {
            return v;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out after {limit:?} waiting for {what}"
        );
        tokio::time::sleep(StdDuration::from_millis(250)).await;
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A directory of its own for this test's files.
fn dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("strims-relayload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A self-signed certificate for 127.0.0.1 in `dir`: its PEM, and its
/// certificate's and key's paths.
fn cert(dir: &std::path::Path) -> (Vec<u8>, PathBuf, PathBuf) {
    let key =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".into(), "localhost".into()]).unwrap();
    let cert_pem = pem("CERTIFICATE", key.cert.der());
    let (cert, key_path) = (dir.join("cert.pem"), dir.join("key.pem"));
    std::fs::write(&cert, &cert_pem).unwrap();
    std::fs::write(
        &key_path,
        pem("PRIVATE KEY", &key.signing_key.serialize_der()),
    )
    .unwrap();
    (cert_pem.into_bytes(), cert, key_path)
}

fn pem(label: &str, der: &[u8]) -> String {
    let b64 = data_encoding::BASE64.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(line).unwrap());
        out.push('\n');
    }
    out + &format!("-----END {label}-----\n")
}

fn profile() -> Profile {
    Profile {
        streams: vec![
            Stream {
                name: None,
                bitrate_bps: 500_000,
                share: Share::Weight(2),
            },
            Stream {
                name: None,
                bitrate_bps: 250_000,
                share: Share::Fixed(1),
            },
        ],
    }
}

/// A home and a relay of `profile`'s streams, the relay paired, linked
/// and assigned the streams' swarms, its metrics watched.
struct Bench {
    dir: PathBuf,
    ca_pem: Vec<u8>,
    public_port: u16,
    home_svc: Svc,
    relay_svc: Svc,
    home: Home,
    listed: Vec<Listed>,
    samples: Rc<RefCell<Vec<RelaySample>>>,
}

impl Bench {
    async fn start(profile: &Profile) -> Bench {
        let dir = dir();
        let (ca_pem, cert, key) = cert(&dir);

        let home_svc = Svc::start(Config {
            servers: vec![ServerConfig::new("127.0.0.1:0", [Service::Api])],
            db: Db::Memory,
            ..Config::default()
        })
        .await
        .unwrap();
        let api = home_svc.addr(Service::Api).unwrap();
        let client = relay::api(&format!("ws://{api}/api"), None).await.unwrap();
        let ingress = SocketAddr::from(([127, 0, 0, 1], free_port()));
        let home = Home::set_up(client, NAME, PASSWORD, profile, ingress)
            .await
            .unwrap();

        let public_port = free_port();
        let mut relay_config = Config {
            servers: vec![
                ServerConfig::new("127.0.0.1:0", [Service::Api]),
                ServerConfig {
                    tls: Some(TlsConfig::new(&cert, &key)),
                    ..ServerConfig::new(
                        format!("127.0.0.1:{public_port}"),
                        [Service::Links, Service::Hls, Service::Bootstrap],
                    )
                },
            ],
            db: Db::Memory,
            device: Some("relay".into()),
            bootstrap: Some(BootstrapConfig {
                networks: Vec::new(),
                ws_url: format!("wss://127.0.0.1:{public_port}"),
            }),
            max_connections: 4096,
            max_connections_per_source: 4096,
            ..Config::default()
        };
        relay_config.app.public_ip = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
        let relay_svc = Svc::start(relay_config).await.unwrap();
        let relay_api = relay_svc.addr(Service::Api).unwrap();
        let relay = Relay::connect(&format!("ws://{relay_api}/api"), None)
            .await
            .unwrap();
        relay
            .pair(NAME, PASSWORD, home.pairing_token().await.unwrap())
            .await
            .unwrap();
        home.link_relay(&format!("wss://127.0.0.1:{public_port}"))
            .await
            .unwrap();

        for (channel, stream) in home.channels.iter().zip(&profile.streams) {
            let (channel, bps) = (channel.clone(), stream.bitrate_bps);
            spawn_local(async move {
                home::publish(&channel, bps, STEP).await.unwrap();
            });
        }
        let listed = eventually("the streams' listings", STEP, || async {
            let l = home.listed().await.ok()?;
            (l.len() == profile.streams.len()).then_some(l)
        })
        .await;
        let ids: Vec<Vec<u8>> = listed.iter().map(|l| l.swarm_id.clone()).collect();
        relay.assign(&home.network_key, &ids).await.unwrap();

        let samples: Rc<RefCell<Vec<RelaySample>>> = Rc::default();
        let mut watch = relay.watch(1000).await.unwrap();
        let s = samples.clone();
        spawn_local(async move {
            let _relay = relay;
            while let Some(Ok(sample)) = watch.next().await {
                s.borrow_mut().push(sample);
            }
        });
        Bench {
            dir,
            ca_pem,
            public_port,
            home_svc,
            relay_svc,
            home,
            listed,
            samples,
        }
    }

    /// `threads` viewer threads for this bench's relay, each viewer's
    /// stream window `window_bytes`.
    fn shards(&self, threads: usize, window_bytes: usize) -> Shards {
        Shards::start(
            threads,
            ViewerConfig {
                bootstrap: format!("https://127.0.0.1:{}", self.public_port),
                network_key: self.home.network_key.clone(),
                ca_pem: self.ca_pem.clone(),
                window_bytes,
                psi: PsiMode::Inline,
                origin_ms: SystemClock.now().unix_millis(),
            },
        )
        .unwrap()
    }

    /// Starts viewers `first..` of each of `streams`, `gap_ms` apart from
    /// `at_ms`.
    fn spawn(&self, shards: &Shards, first: usize, streams: &[usize], at_ms: i64, gap_ms: i64) {
        for (i, &stream) in streams.iter().enumerate() {
            let l = &self.listed[stream];
            let target = Target {
                swarm_uri: l.swarm_uri.clone(),
                mime_type: l.mime_type.clone(),
            };
            shards.spawn(first + i, stream, target, at_ms + gap_ms * i as i64);
        }
    }

    /// The relay's first snapshot after now.
    async fn next_sample(&self) -> RelaySample {
        let at = self.samples.borrow().len();
        eventually("a relay snapshot", STEP, || {
            let s = self.samples.borrow().get(at).cloned();
            async move { s }
        })
        .await
    }

    async fn stop(self) {
        self.relay_svc.stop().await;
        self.home_svc.stop().await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Drains `shards` until each of its viewers has read a unit, for at most
/// `limit`, adding their reads to `reads`: those yet to read one, with
/// their phases and join times. Panics on a failed viewer.
async fn play(
    shards: &Shards,
    reads: &mut [usize],
    limit: StdDuration,
) -> Vec<(usize, Phase, Option<i64>)> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let mut waiting = Vec::new();
        for r in shards.drain().await {
            if let Phase::Failed(e) = &r.phase {
                panic!("viewer {} failed: {e}", r.viewer);
            }
            reads[r.viewer] += r.reads.len();
            if reads[r.viewer] == 0 {
                waiting.push((r.viewer, r.phase, r.joined_ms));
            }
        }
        if waiting.is_empty() || tokio::time::Instant::now() >= deadline {
            return waiting;
        }
        tokio::time::sleep(StdDuration::from_secs(1)).await;
    }
}

#[test]
fn a_relays_swarms_carry_a_profiles_viewers() {
    run(async {
        tokio::time::timeout(StdDuration::from_secs(300), async {
            let profile = profile();
            let bench = Bench::start(&profile).await;
            let shards = bench.shards(2, 2 << 20);
            // Three viewers of the weighted stream, one of the fixed one.
            let streams = [0, 0, 0, 1];
            bench.spawn(&shards, 0, &streams, 0, 317);
            let mut reads = vec![0usize; streams.len()];
            let waiting = play(&shards, &mut reads, STEP).await;
            assert!(waiting.is_empty(), "viewers yet to read: {waiting:?}");
            // A window of play, then the viewers' totals and a later
            // relay snapshot.
            tokio::time::sleep(StdDuration::from_secs(20)).await;
            let last = shards.drain().await;
            for r in &last {
                reads[r.viewer] += r.reads.len();
            }
            let sample = bench.next_sample().await;

            assert_eq!(last.len(), streams.len());
            for r in &last {
                assert_eq!(r.stream, streams[r.viewer]);
                assert_eq!(r.phase, Phase::Watching, "viewer {}", r.viewer);
                assert!(r.first_read_ms.is_some(), "viewer {} played", r.viewer);
                assert_eq!(r.served_bytes, 0, "viewer {} served", r.viewer);
            }
            for (stream, l) in bench.listed.iter().enumerate() {
                let viewers = streams.iter().filter(|&&s| s == stream).count() as u64;
                let swarm = sample
                    .swarms
                    .iter()
                    .find(|s| s.id == l.swarm_id)
                    .expect("the relay runs every assigned swarm");
                assert!(
                    swarm.channels > viewers,
                    "stream {stream}: {} channels for {viewers} viewers and the source",
                    swarm.channels
                );
            }
            let read: u64 = last.iter().map(|r| r.read_bytes).sum();
            assert!(
                sample.written_bytes >= read,
                "the relay wrote {} bytes, its viewers read {read}",
                sample.written_bytes
            );
            eprintln!(
                "viewers read {reads:?} units and {read} bytes; the relay wrote {} bytes",
                sample.written_bytes
            );

            shards.stop().await;
            bench.stop().await;
        })
        .await
        .expect("the ramp finishes in time");
    });
}

/// This process's resident bytes.
fn rss_bytes() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let kb: u64 = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
        .unwrap();
    kb * 1024
}

/// The CPU seconds the viewer threads have taken.
fn viewer_cpu_s() -> f64 {
    let mut ticks = 0u64;
    for t in std::fs::read_dir("/proc/self/task").unwrap() {
        let path = t.unwrap().path();
        let comm = std::fs::read_to_string(path.join("comm")).unwrap_or_default();
        if !comm.starts_with("viewers-") {
            continue;
        }
        let stat = std::fs::read_to_string(path.join("stat")).unwrap_or_default();
        let after = stat.rsplit_once(") ").map_or("", |(_, a)| a);
        let fields: Vec<&str> = after.split_whitespace().collect();
        // utime and stime: the stat line's 14th and 15th fields.
        ticks += fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap();
    }
    ticks as f64 / 100.0
}

/// The load generator's cost per viewer of a 3 Mbit/s stream with an
/// 8 MiB window: its viewer threads' CPU and the process's resident
/// memory, printed.
#[test]
#[ignore = "a measurement, not a check"]
fn viewer_cost() {
    const VIEWERS: usize = 40;
    const BATCH: usize = 4;
    const WINDOW: StdDuration = StdDuration::from_secs(30);
    run(async {
        let profile = Profile {
            streams: vec![Stream {
                name: None,
                bitrate_bps: 3_000_000,
                share: Share::Weight(1),
            }],
        };
        let bench = Bench::start(&profile).await;
        let shards = bench.shards(4, 8 << 20);
        let before = rss_bytes();
        // A joiner whose certificate renewal the relay fails to forward
        // waits minutes to retry, and the relay forwards at most 8 at
        // once: viewers join in batches, and those that don't play are
        // left out of the per-viewer figures.
        let mut reads = Vec::new();
        let mut stalled = 0;
        for first in (0..VIEWERS).step_by(BATCH) {
            let n = BATCH.min(VIEWERS - first);
            let at = SystemClock.now().unix_millis() - shards.origin_ms();
            bench.spawn(&shards, first, &vec![0; n], at, 100);
            reads.resize(first + n, 0);
            stalled = play(&shards, &mut reads, StdDuration::from_secs(20))
                .await
                .len();
        }
        let playing = (VIEWERS - stalled) as f64;
        let read0: u64 = shards.drain().await.iter().map(|r| r.read_bytes).sum();
        let cpu0 = viewer_cpu_s();
        tokio::time::sleep(WINDOW).await;
        let cpu = viewer_cpu_s() - cpu0;
        let after = rss_bytes();
        let last = shards.drain().await;
        let read = last.iter().map(|r| r.read_bytes).sum::<u64>() - read0;
        let failed = last
            .iter()
            .filter(|r| matches!(r.phase, Phase::Failed(_)))
            .count();
        eprintln!(
            "{VIEWERS} viewers of 3 Mbit/s ({stalled} stalled, {failed} failed): \
             {:.4} cores and {:.1} MB resident per playing viewer, \
             {:.1} Mbit/s read in all",
            cpu / WINDOW.as_secs_f64() / playing,
            after.saturating_sub(before) as f64 / playing / 1e6,
            read as f64 * 8.0 / 1e6 / WINDOW.as_secs_f64(),
        );
        shards.stop().await;
        bench.stop().await;
    });
}
