// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Field masks over the generated metrics types: parsing paths, checking
//! them against `Metrics`, and clearing what a mask leaves out.

// Tests panic on failure by design.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use strims_proto::debug::v1::MockStream;
use strims_proto::mask::{FieldMask, Masked};
use strims_proto::metrics::v1::{
    ChannelInfo, ChannelStats, DebugMetrics, DriverMetrics, HostMetrics, MemoryMetrics, Metrics,
    MetricsSnapshot, NodeMetrics, RunnerMetrics, RunnerPeerInfo, TransferMetricsSnapshot,
};

fn mask(paths: &[&str]) -> FieldMask {
    FieldMask::parse(paths).unwrap()
}

/// The path a mask of `paths` is refused for, by parsing or by `Metrics`.
fn refused(paths: &[&str]) -> String {
    let e = FieldMask::parse(paths)
        .and_then(|m| Metrics::check(&m))
        .unwrap_err();
    assert!(e.to_string().contains(e.path()), "{e}");
    e.path().to_owned()
}

fn rate(count: u64, rate: u64) -> Option<TransferMetricsSnapshot> {
    Some(TransferMetricsSnapshot { count, rate })
}

fn channel(swarm: u64, written: u64) -> ChannelInfo {
    ChannelInfo {
        swarm,
        channel: swarm + 10,
        peer_channel: swarm + 20,
        metrics: Some(MetricsSnapshot {
            read: rate(1, 2),
            write: rate(written, written / 2),
        }),
        stats: Some(ChannelStats::default()),
    }
}

/// A snapshot with a value in every part the tests mask.
fn snapshot() -> Metrics {
    Metrics {
        time: 7,
        memory: Some(MemoryMetrics {
            live_bytes: 1,
            ..MemoryMetrics::default()
        }),
        node: Some(NodeMetrics {
            host: Some(HostMetrics {
                links_active: 2,
                ..HostMetrics::default()
            }),
            driver: Some(DriverMetrics {
                bytes_read: 3,
                bytes_written: 4,
                ..DriverMetrics::default()
            }),
            runner: Some(RunnerMetrics {
                peers: vec![
                    RunnerPeerInfo {
                        host_id: vec![1],
                        channels: vec![channel(1, 100), channel(2, 200)],
                        ..RunnerPeerInfo::default()
                    },
                    RunnerPeerInfo {
                        host_id: vec![2],
                        channels: vec![channel(1, 300)],
                        ..RunnerPeerInfo::default()
                    },
                ],
                ..RunnerMetrics::default()
            }),
            ..NodeMetrics::default()
        }),
        debug: Some(DebugMetrics {
            segments_read: 5,
            mock_streams: vec![MockStream {
                id: 9,
                listing_id: Some(11),
                ..MockStream::default()
            }],
            ..DebugMetrics::default()
        }),
        ..Metrics::default()
    }
}

#[test]
fn paths_parse_into_a_tree_where_a_shorter_path_wins() {
    assert!(FieldMask::parse::<&str>(&[]).unwrap().is_whole());
    assert_eq!(
        mask(&[
            "node.driver.bytes_read",
            "time",
            "node",
            "node.host",
            "time"
        ]),
        mask(&["node", "time"])
    );
    assert_eq!(
        mask(&["node.driver.bytes_read", "node.driver"]),
        mask(&["node.driver"])
    );
    let m = mask(&["node.driver", "node.host.links_active"]);
    let node = m.field("node").unwrap();
    assert!(!node.is_whole());
    assert!(node.field("driver").unwrap().is_whole());
    assert!(node.field("links").is_none());
    assert_eq!(
        node.fields().map(|(n, _)| n).collect::<Vec<_>>(),
        ["driver", "host"]
    );
    for path in ["", "node.", ".node", "node..driver"] {
        assert_eq!(refused(&["time", path]), path);
    }
}

#[test]
fn a_path_must_name_a_field_at_every_step() {
    assert_eq!(refused(&["nodes"]), "nodes");
    assert_eq!(refused(&["time", "node.drivr"]), "node.drivr");
    assert_eq!(refused(&["time.seconds"]), "time.seconds");
    assert_eq!(
        refused(&["node.driver.bytes_read.low"]),
        "node.driver.bytes_read.low"
    );
    // Wrappers are leaves: their value is the field's.
    assert_eq!(
        refused(&["debug.mock_streams.listing_id.value"]),
        "debug.mock_streams.listing_id.value"
    );
    for ok in [
        &[][..],
        &["node.runner.peers.channels.metrics.write.rate"],
        &["debug.mock_streams.listing_id", "directory.metrics.server"],
    ] {
        Metrics::check(&mask(ok)).unwrap();
    }
}

#[test]
fn retain_clears_what_the_mask_leaves_out() {
    let mut m = snapshot();
    m.retain(&mask(&[]));
    assert_eq!(m, snapshot());

    let mut m = snapshot();
    m.retain(&mask(&[
        "time",
        "node.driver.bytes_written",
        "node.runner.peers.channels.swarm",
        "node.runner.peers.channels.metrics.write",
        "debug.mock_streams",
    ]));
    let channel = |swarm: u64, written: u64| ChannelInfo {
        swarm,
        metrics: Some(MetricsSnapshot {
            read: None,
            write: rate(written, written / 2),
        }),
        ..ChannelInfo::default()
    };
    let want = Metrics {
        time: 7,
        node: Some(NodeMetrics {
            driver: Some(DriverMetrics {
                bytes_written: 4,
                ..DriverMetrics::default()
            }),
            runner: Some(RunnerMetrics {
                peers: vec![
                    RunnerPeerInfo {
                        channels: vec![channel(1, 100), channel(2, 200)],
                        ..RunnerPeerInfo::default()
                    },
                    RunnerPeerInfo {
                        channels: vec![channel(1, 300)],
                        ..RunnerPeerInfo::default()
                    },
                ],
                ..RunnerMetrics::default()
            }),
            ..NodeMetrics::default()
        }),
        debug: Some(DebugMetrics {
            mock_streams: snapshot().debug.unwrap().mock_streams,
            ..DebugMetrics::default()
        }),
        ..Metrics::default()
    };
    assert_eq!(m, want);
}

#[test]
fn a_named_message_is_kept_whole() {
    let mut m = snapshot();
    m.retain(&mask(&["node.driver", "debug"]));
    let full = snapshot();
    assert_eq!(m.node.unwrap().driver, full.node.unwrap().driver);
    assert_eq!(m.debug, full.debug);
    assert!(m.memory.is_none() && m.time == 0);
}
