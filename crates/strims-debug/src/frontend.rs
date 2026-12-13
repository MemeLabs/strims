// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The UI's `strims.debug.v1.Debug` calls, served by [`DebugFrontend`],
//! and the control's part of the node's metrics ([`metrics`]).
//!
//! - `GetConfig` and `SetConfig`: the device's debug config. A `SetConfig`
//!   without a config stores the default one. A config's network key is
//!   empty or names one of the profile's networks.
//! - `StartMockStream` answers the new stream's id once its swarm is
//!   created ([`DebugControl::start_mock_stream`]); `StopMockStream` of an
//!   id no mock stream has does nothing, and `ListMockStreams` lists the
//!   node's mock streams in id order.
//!
//! A refused call answers with its [`DebugError`](crate::DebugError)'s
//! message ([`DebugError::to_rpc`](crate::DebugError::to_rpc)).

use std::rc::Rc;

use strims_base::time::{Duration, Time};
use strims_directory::Host;
use strims_kv::Kv;
use strims_proto::ErrorCoded;
use strims_proto::debug::v1::{
    DebugService, GetConfigRequest, GetConfigResponse, ListMockStreamsRequest,
    ListMockStreamsResponse, MockStream, SetConfigRequest, SetConfigResponse,
    StartMockStreamRequest, StartMockStreamResponse, StopMockStreamRequest, StopMockStreamResponse,
    register_debug_service,
};
use strims_proto::metrics::v1::{DebugMetrics, MockStreamReader};
use strims_proto::service::{Context, Error as RpcError};
use strims_rpc::{Router, Timer};

use crate::{DebugControl, MockStreamInfo, ReaderInfo};

/// Serves the UI's debug calls on a node's debug control; see the
/// [module docs](self).
pub struct DebugFrontend<K: Kv, H: Host, T: Timer> {
    control: DebugControl<K, H, T>,
}

impl<K: Kv, H: Host, T: Timer> DebugFrontend<K, H, T> {
    /// The frontend of `control`.
    pub fn new(control: DebugControl<K, H, T>) -> Self {
        DebugFrontend { control }
    }
}

/// Serves the debug frontend of `control` on `router`.
pub fn bind_frontend<K: Kv, H: Host, T: Timer>(router: &Router, control: &DebugControl<K, H, T>) {
    let mut router = router.clone();
    register_debug_service(&mut router, Rc::new(DebugFrontend::new(control.clone())));
}

fn mock_stream(m: MockStreamInfo) -> MockStream {
    let MockStreamInfo {
        id,
        network_key,
        swarm_uri,
        bitrate_kbps,
        segment_interval_ms,
        timeout_ms,
        started_at,
        segments,
        bytes_written,
        listing_id,
    } = m;
    MockStream {
        id,
        network_key,
        swarm_uri,
        bitrate_kbps,
        segment_interval_ms,
        timeout_ms,
        started_at: started_at.unix_nanos(),
        segments,
        bytes_written,
        listing_id,
    }
}

fn reader(r: ReaderInfo) -> MockStreamReader {
    let ReaderInfo {
        network_key,
        listing_id,
        swarm_id,
        id,
        segments,
        malformed,
        discontinuities,
        latency,
        last_segment_at,
        started_at,
    } = r;
    MockStreamReader {
        network_key,
        listing_id,
        swarm_id: swarm_id.as_bytes().to_vec(),
        id,
        segments,
        malformed,
        discontinuities,
        latency: latency.map(Duration::as_nanos),
        last_segment_at: last_segment_at.map(Time::unix_nanos),
        started_at: started_at.unix_nanos(),
    }
}

/// The control's counters, mock streams and readers, as the node's metrics
/// report them.
pub fn metrics<K: Kv, H: Host, T: Timer>(control: &DebugControl<K, H, T>) -> DebugMetrics {
    let crate::Metrics {
        mock_streams_started,
        mock_streams_ended,
        segments_written,
        write_errors,
        readers_started,
        readers_ended,
        segments_read,
        read_errors,
        host_errors,
        store_errors,
        store_lags,
    } = control.metrics();
    DebugMetrics {
        mock_streams_started,
        mock_streams_ended,
        segments_written,
        write_errors,
        readers_started,
        readers_ended,
        segments_read,
        read_errors,
        host_errors,
        store_errors,
        store_lags,
        mock_streams: control
            .mock_streams()
            .into_iter()
            .map(mock_stream)
            .collect(),
        readers: control.readers().into_iter().map(reader).collect(),
    }
}

impl<K: Kv, H: Host, T: Timer> DebugService for DebugFrontend<K, H, T> {
    async fn get_config(
        &self,
        _: &Context,
        _: GetConfigRequest,
    ) -> Result<GetConfigResponse, RpcError> {
        let config = self.control.config().await.map_err(|e| e.to_rpc())?;
        Ok(GetConfigResponse {
            config: Some(config),
        })
    }

    async fn set_config(
        &self,
        _: &Context,
        req: SetConfigRequest,
    ) -> Result<SetConfigResponse, RpcError> {
        let config = self
            .control
            .set_config(req.config.unwrap_or_default())
            .await
            .map_err(|e| e.to_rpc())?;
        Ok(SetConfigResponse {
            config: Some(config),
        })
    }

    async fn start_mock_stream(
        &self,
        _: &Context,
        req: StartMockStreamRequest,
    ) -> Result<StartMockStreamResponse, RpcError> {
        let id = self
            .control
            .start_mock_stream(
                req.bitrate_kbps,
                req.segment_interval_ms,
                req.timeout_ms,
                req.network_key,
            )
            .await
            .map_err(|e| e.to_rpc())?;
        Ok(StartMockStreamResponse { id })
    }

    async fn stop_mock_stream(
        &self,
        _: &Context,
        req: StopMockStreamRequest,
    ) -> Result<StopMockStreamResponse, RpcError> {
        self.control.stop_mock_stream(req.id);
        Ok(StopMockStreamResponse {})
    }

    async fn list_mock_streams(
        &self,
        _: &Context,
        _: ListMockStreamsRequest,
    ) -> Result<ListMockStreamsResponse, RpcError> {
        let mock_streams = self
            .control
            .mock_streams()
            .into_iter()
            .map(mock_stream)
            .collect();
        Ok(ListMockStreamsResponse { mock_streams })
    }
}
