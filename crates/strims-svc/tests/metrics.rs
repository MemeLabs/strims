// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A service's metrics frontend over its API: snapshots of the profile's
//! node, its controls and the platform's heap, whole or of the fields a
//! request names.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use std::time::Duration as StdDuration;

use futures_util::StreamExt;
use strims_node::app::MemoryMetrics;
use strims_proto::metrics::v1::errors::ErrorCode;
use strims_proto::metrics::v1::{MetricsFrontendClient, ReadMetricsRequest, WatchMetricsRequest};
use strims_proto::service::{CallError, Error as RpcError};
use strims_rpc::Client;
use support::video::Profile;
use support::*;

const HEAP: MemoryMetrics = MemoryMetrics {
    live_bytes: 7,
    peak_bytes: 11,
    allocated_bytes: 13,
    allocations: 17,
    deallocations: 19,
    reallocations: 23,
    linear_memory_bytes: 0,
};

fn heap() -> MemoryMetrics {
    HEAP
}

fn metrics(client: Client) -> MetricsFrontendClient<Client> {
    MetricsFrontendClient::new(client)
}

#[test]
fn the_snapshot_reports_the_node_and_the_platforms_memory() {
    run(async {
        let mut config = local_config();
        config.app.memory = Some(heap);
        let alice = Profile::sign_up(config).await;

        let m = metrics(alice.client())
            .read_metrics(&ReadMetricsRequest::default())
            .await
            .unwrap()
            .metrics
            .unwrap();
        let memory = m.memory.unwrap();
        assert_eq!(
            (memory.live_bytes, memory.peak_bytes, memory.allocated_bytes),
            (7, 11, 13)
        );
        assert_eq!(
            (
                memory.allocations,
                memory.deallocations,
                memory.reallocations
            ),
            (17, 19, 23)
        );
        assert!(m.time > 0);
        let driver = m.node.unwrap().driver.unwrap();
        assert!(driver.loop_iterations > 0 && driver.queries > 0);
        assert!(m.network.is_some() && m.transfer.is_some() && m.video.is_some());
        assert!(m.debug.unwrap().mock_streams.is_empty());
        alice.svc.stop().await;
    });
}

#[test]
fn a_service_without_heap_counters_leaves_the_heap_out() {
    run(async {
        let alice = Profile::sign_up(local_config()).await;
        let m = metrics(alice.client())
            .read_metrics(&ReadMetricsRequest::default())
            .await
            .unwrap()
            .metrics
            .unwrap();
        assert!(m.memory.is_none());
        assert!(m.node.is_some());
        alice.svc.stop().await;
    });
}

#[test]
fn watch_metrics_answers_snapshots_over_the_api() {
    run(async {
        let alice = Profile::sign_up(local_config()).await;
        let mut watch = metrics(alice.client())
            .watch_metrics(&WatchMetricsRequest {
                interval_ms: 250,
                ..WatchMetricsRequest::default()
            })
            .await
            .unwrap();
        let mut times = Vec::new();
        for _ in 0..3 {
            let next = tokio::time::timeout(StdDuration::from_secs(10), watch.next()).await;
            let m = next.unwrap().unwrap().unwrap().metrics.unwrap();
            assert!(m.node.is_some());
            times.push(m.time);
        }
        for pair in times.windows(2) {
            assert!(
                pair[1] - pair[0] >= 200_000_000,
                "snapshots {times:?} came faster than the interval"
            );
        }
        drop(watch);
        alice.svc.stop().await;
    });
}

/// The remote error a refused call answers, from its call or its stream.
async fn watch_refusal(client: &MetricsFrontendClient<Client>, fields: &[&str]) -> RpcError {
    let req = WatchMetricsRequest {
        interval_ms: 250,
        fields: fields.iter().map(|&f| f.to_owned()).collect(),
    };
    match client.watch_metrics(&req).await {
        Err(CallError::Remote(e)) => e,
        Ok(mut s) => match s.next().await {
            Some(Err(CallError::Remote(e))) => e,
            r => panic!("not refused: {r:?}"),
        },
        Err(e) => panic!("not refused: {e:?}"),
    }
}

#[test]
fn a_masked_snapshot_answers_only_the_fields_it_names() {
    run(async {
        let mut config = local_config();
        config.app.memory = Some(heap);
        let alice = Profile::sign_up(config).await;
        let req = ReadMetricsRequest {
            fields: ["time", "node.driver.loop_iterations", "debug.mock_streams"]
                .map(String::from)
                .to_vec(),
        };
        let m = metrics(alice.client())
            .read_metrics(&req)
            .await
            .unwrap()
            .metrics
            .unwrap();
        assert!(m.time > 0);
        let node = m.node.unwrap();
        let driver = node.driver.unwrap();
        assert!(driver.loop_iterations > 0);
        assert_eq!(driver.queries, 0);
        assert!(node.host.is_none() && node.runner.is_none());
        assert!(m.memory.is_none() && m.network.is_none() && m.video.is_none());
        let debug = m.debug.unwrap();
        assert!(debug.mock_streams.is_empty());
        alice.svc.stop().await;
    });
}

#[test]
fn a_path_that_names_no_field_is_refused() {
    run(async {
        let alice = Profile::sign_up(local_config()).await;
        let client = metrics(alice.client());
        let req = ReadMetricsRequest {
            fields: vec!["node.drivr".to_owned()],
        };
        let e = match client.read_metrics(&req).await {
            Err(CallError::Remote(e)) => e,
            r => panic!("not refused: {r:?}"),
        };
        assert_eq!(e.code, ErrorCode::UnknownField as i32);
        assert!(e.message.contains("node.drivr"), "{}", e.message);

        let e = watch_refusal(&client, &["node.driver.loop_iterations.x"]).await;
        assert_eq!(e.code, ErrorCode::UnknownField as i32);
        assert!(
            e.message.contains("node.driver.loop_iterations.x"),
            "{}",
            e.message
        );
        alice.svc.stop().await;
    });
}
