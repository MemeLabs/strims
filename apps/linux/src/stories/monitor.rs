// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The activity monitor.

use std::f64::consts::TAU;
use std::rc::Rc;

use prost::Message as _;
use strims_proto::debug::v1::MockStream;
use strims_proto::metrics::v1::{
    ChannelInfo, DebugMetrics, DriverMetrics, LinkInfo, LinkKind, LinkMetrics, MemoryMetrics,
    Metrics, MetricsSnapshot, MockStreamReader, NetworkInfo, NodeMetrics, RunnerMetrics,
    RunnerPeerInfo, SwarmInfo, TransferMetricsSnapshot, WatchMetricsResponse,
};

use super::fixtures::{self, EPOCH, World};
use super::*;
use crate::api::Reply;
use crate::ui::monitor::Monitor;

const SIZE: (i32, i32) = (760, 720);
const SMALL: (i32, i32) = (360, 480);

pub const STORIES: &[Story] = &[
    story("Monitor/Activity", SIZE, |w, _| {
        monitor(w, World::Full, "activity")
    }),
    story("Monitor/Activity Small", SMALL, |w, _| {
        monitor(w, World::Full, "activity")
    }),
    story("Monitor/Swarms Small", SMALL, |w, _| {
        monitor(w, World::Full, "swarms")
    }),
    story("Monitor/Player Small", SMALL, |w, _| {
        monitor(w, World::Full, "player")
    }),
    story("Monitor/Mock Streams Small", SMALL, |w, _| {
        monitor(w, World::Full, "mock")
    }),
    story("Monitor/RTC Small", SMALL, |w, _| {
        monitor(w, World::Full, "rtc")
    }),
    story("Monitor/Snapshot Small", SMALL, |w, _| {
        monitor(w, World::Full, "snapshot")
    }),
    story("Monitor/Activity No Heap", SIZE, |w, _| {
        monitor(w, World::New, "activity")
    }),
    story("Monitor/Swarms", SIZE, |w, _| {
        monitor(w, World::Full, "swarms")
    }),
    story("Monitor/No Swarms", SIZE, |w, _| {
        monitor(w, World::New, "swarms")
    }),
    story("Monitor/Player", SIZE, |w, _| {
        monitor(w, World::Full, "player")
    }),
    story("Monitor/No Player", SIZE, |w, _| {
        monitor(w, World::New, "player")
    }),
    story("Monitor/Mock Streams", SIZE, |w, _| {
        monitor(w, World::Full, "mock")
    }),
    story("Monitor/RTC", SIZE, |w, _| monitor(w, World::Full, "rtc")),
    story("Monitor/Snapshot", SIZE, |w, _| {
        monitor(w, World::Full, "snapshot")
    }),
    story("Monitor/Snapshot Open", SIZE, |w, _| {
        let select = monitor(w, World::Full, "snapshot");
        let root = w.clone();
        Box::new(move || {
            select();
            if let Some(list) = find::<gtk::ListView>(&root, &|_| true) {
                // The node, its links, and the first of them.
                for row in [2u32, 6, 7] {
                    list.emit_by_name::<()>("activate", &[&row]);
                }
            }
        })
    }),
    story("Monitor/Waiting", SIZE, |w, _| {
        monitor(w, World::Quiet, "activity")
    }),
    story("Monitor/Error", SIZE, |w, _| {
        monitor(w, World::Broken, "activity")
    }),
];

fn monitor(root: &adw::ToastOverlay, world: World, tab: &'static str) -> After {
    let rows = if world == World::Full {
        player()
    } else {
        Vec::new()
    };
    let monitor = Monitor::new(&fixtures::api(world), Rc::new(move || rows.clone()));
    root.set_child(Some(monitor.widget()));
    keep(root, monitor.clone());
    Box::new(move || monitor.select(tab))
}

fn player() -> Vec<(String, String)> {
    [
        ("Codecs", "avc1.640028, mp4a.40.2"),
        ("Resolution", "1920×1080"),
        ("Playout delay", "1.00 s, target 1.06 s"),
        ("Bitrate", "5.14 Mb/s"),
        ("Stalls", "2, 4.6 s"),
        ("Frames", "2 dropped of 12060"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect()
}

/// `base` on average, up to `amplitude` off it, over `period` samples.
fn wave(i: u32, base: f64, amplitude: f64, period: f64) -> f64 {
    base + amplitude * (TAU * f64::from(i) / period).sin()
}

/// A counter that grows by the wave.
fn counter(i: u32, base: f64, amplitude: f64, period: f64) -> u64 {
    (0..=i)
        .map(|j| wave(j, base, amplitude, period))
        .sum::<f64>() as u64
}

/// A minute of a node's metrics; `World::New`'s is alone, and counts no heap.
pub fn watch(world: World) -> Reply {
    if world == World::Quiet {
        return Reply::Pending;
    }
    let samples = (0..60).map(|i| {
        WatchMetricsResponse {
            metrics: Some(metrics(i, world == World::Full)),
        }
        .encode_to_vec()
    });
    Reply::Values(samples.collect())
}

fn metrics(i: u32, full: bool) -> Metrics {
    let links = [
        (0x4a, LinkKind::Webrtc, 180e3),
        (0xf7, LinkKind::Webrtc, 95e3),
        (0x1e, LinkKind::Ws, 40e3),
        (0x03, LinkKind::Tcp, 12e3),
    ];
    let swarms = [(1, "comfy stream 1080p", 600e3), (2, "", 150e3)];
    let count = |count| Some(TransferMetricsSnapshot { count, rate: 0 });
    let mut m = Metrics {
        time: (EPOCH + i64::from(i) * 1000) * 1_000_000,
        node: Some(NodeMetrics {
            driver: Some(DriverMetrics {
                loop_iterations: counter(i, 2400.0, 800.0, 20.0),
                queries: counter(i, 380.0, 120.0, 35.0),
                query_wakes: counter(i, 120.0, 60.0, 15.0),
                webrtc_connections: 5,
                webrtc_opened: 3,
                webrtc_closed: 1,
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    if !full {
        return m;
    }
    m.memory = Some(MemoryMetrics {
        live_bytes: wave(i, 48e6, 6e6, 40.0) as u64,
        peak_bytes: 64_000_000 + u64::from(i) * 20_000,
        allocated_bytes: counter(i, 9e6, 3e6, 25.0),
        allocations: counter(i, 42e3, 12e3, 30.0),
        ..Default::default()
    });
    if let Some(node) = &mut m.node {
        node.links = links
            .iter()
            .zip(0u32..)
            .map(|((host, kind, rate), n)| LinkInfo {
                host_id: vec![*host; 32],
                kind: (*kind).into(),
                mtu: 1200,
                metrics: Some(LinkMetrics {
                    read_bytes: counter(i, *rate, rate / 3.0, 24.0 + f64::from(n) * 6.0),
                    read_count: counter(i, rate / 1e3, rate / 3e3, 24.0),
                    write_bytes: counter(i, rate * 0.6, rate / 4.0, 30.0 + f64::from(n) * 4.0),
                    write_count: counter(i, rate / 14e2, rate / 4e3, 30.0),
                }),
                ..Default::default()
            })
            .collect();
        node.runner = Some(RunnerMetrics {
            swarms: swarms
                .iter()
                .map(|(swarm, label, _)| SwarmInfo {
                    swarm: *swarm,
                    id: vec![0x77; 32],
                    label: (*label).into(),
                    channels: 4,
                    ..Default::default()
                })
                .collect(),
            peers: links
                .iter()
                .zip(1u32..)
                .map(|((host, ..), n)| RunnerPeerInfo {
                    host_id: vec![*host; 32],
                    channels: swarms
                        .iter()
                        .map(|(swarm, _, rate)| {
                            let read = rate / f64::from(n);
                            let write = rate / f64::from(2 * n + 2);
                            ChannelInfo {
                                swarm: *swarm,
                                metrics: Some(MetricsSnapshot {
                                    read: count(counter(i, read, read / 3.0, 28.0)),
                                    write: count(counter(i, write, write / 3.0, 22.0)),
                                }),
                                ..Default::default()
                            }
                        })
                        .collect(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
        node.networks = vec![NetworkInfo {
            network: 1,
            links: 4,
            ..Default::default()
        }];
    }
    let stream = |id, bitrate_kbps, segment_interval_ms, segments, size| MockStream {
        id,
        bitrate_kbps,
        segment_interval_ms,
        segments,
        bytes_written: segments * size,
        ..Default::default()
    };
    let reader = |listing_id, id, segments, latency: f64| MockStreamReader {
        network_key: fixtures::network_key(1),
        listing_id,
        id,
        segments,
        latency: Some((latency * 1e9) as i64),
        ..Default::default()
    };
    let n = u64::from(i);
    m.debug = Some(DebugMetrics {
        mock_streams: vec![
            stream(1, 4500, 500, n * 2, 280_000),
            stream(2, 1200, 1000, n, 150_000),
        ],
        readers: vec![
            reader(41, Some(1), n * 2, wave(i, 0.85, 0.25, 30.0)),
            reader(42, None, n, wave(i, 1.6, 0.5, 45.0)),
        ],
        ..Default::default()
    });
    m
}
