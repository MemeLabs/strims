// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { default as strims_rpc_Host, UnaryCallOptions as strims_rpc_UnaryCallOptions } from "@memelabs/protobuf/lib/rpc/host";
import type strims_rpc_Service from "@memelabs/protobuf/lib/rpc/service";
import type { Call as strims_rpc_Call } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";
import type { Readable as GenericReadable } from "@memelabs/protobuf/lib/rpc/stream";

import {
  type IReadMetricsRequest as strims_metrics_v1_IReadMetricsRequest,
  ReadMetricsRequest as strims_metrics_v1_ReadMetricsRequest,
  ReadMetricsResponse as strims_metrics_v1_ReadMetricsResponse,
  type IWatchMetricsRequest as strims_metrics_v1_IWatchMetricsRequest,
  WatchMetricsRequest as strims_metrics_v1_WatchMetricsRequest,
  WatchMetricsResponse as strims_metrics_v1_WatchMetricsResponse,
} from "./metrics.pb";

/** A running profile's metrics. */
export interface MetricsFrontendService {
  readMetrics(req: strims_metrics_v1_ReadMetricsRequest, call: strims_rpc_Call): Promise<strims_metrics_v1_ReadMetricsResponse> | strims_metrics_v1_ReadMetricsResponse;
  /** A snapshot at once, then one every interval. */
  watchMetrics(req: strims_metrics_v1_WatchMetricsRequest, call: strims_rpc_Call): GenericReadable<strims_metrics_v1_WatchMetricsResponse>;
}

export class UnimplementedMetricsFrontendService implements MetricsFrontendService {
  // eslint-disable-next-line @typescript-eslint/no-unused-vars
  readMetrics(req: strims_metrics_v1_ReadMetricsRequest, call: strims_rpc_Call): Promise<strims_metrics_v1_ReadMetricsResponse> | strims_metrics_v1_ReadMetricsResponse { throw new Error("not implemented"); }
  // eslint-disable-next-line @typescript-eslint/no-unused-vars
  watchMetrics(req: strims_metrics_v1_WatchMetricsRequest, call: strims_rpc_Call): GenericReadable<strims_metrics_v1_WatchMetricsResponse> { throw new Error("not implemented"); }
}

export const registerMetricsFrontendService = (host: strims_rpc_Service, service: MetricsFrontendService): void => {
  host.registerMethod<strims_metrics_v1_ReadMetricsRequest, strims_metrics_v1_ReadMetricsResponse>("strims.metrics.v1.MetricsFrontend.ReadMetrics", (req, call) => service.readMetrics(req, call), strims_metrics_v1_ReadMetricsRequest);
  host.registerMethod<strims_metrics_v1_WatchMetricsRequest, strims_metrics_v1_WatchMetricsResponse>("strims.metrics.v1.MetricsFrontend.WatchMetrics", (req, call) => service.watchMetrics(req, call), strims_metrics_v1_WatchMetricsRequest);
}

/** A running profile's metrics. */
export class MetricsFrontendClient {
  constructor(private readonly host: strims_rpc_Host) {}

  public readMetrics(req?: strims_metrics_v1_IReadMetricsRequest, opts?: strims_rpc_UnaryCallOptions): Promise<strims_metrics_v1_ReadMetricsResponse> {
    return this.host.expectOne(this.host.call("strims.metrics.v1.MetricsFrontend.ReadMetrics", new strims_metrics_v1_ReadMetricsRequest(req)), strims_metrics_v1_ReadMetricsResponse, opts);
  }

  /** A snapshot at once, then one every interval. */
  public watchMetrics(req?: strims_metrics_v1_IWatchMetricsRequest): GenericReadable<strims_metrics_v1_WatchMetricsResponse> {
    return this.host.expectMany(this.host.call("strims.metrics.v1.MetricsFrontend.WatchMetrics", new strims_metrics_v1_WatchMetricsRequest(req)), strims_metrics_v1_WatchMetricsResponse);
  }
}

