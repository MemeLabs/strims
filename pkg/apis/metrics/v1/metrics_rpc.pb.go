// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package metricsv1

import (
	"context"

	"github.com/MemeLabs/protobuf/pkg/rpc"
)

// RegisterMetricsFrontendService ...
func RegisterMetricsFrontendService(host rpc.ServiceRegistry, service MetricsFrontendService) {
	host.RegisterMethod("strims.metrics.v1.MetricsFrontend.ReadMetrics", service.ReadMetrics)
	host.RegisterMethod("strims.metrics.v1.MetricsFrontend.WatchMetrics", service.WatchMetrics)
}

// A running profile's metrics.
type MetricsFrontendService interface {
	ReadMetrics(
		ctx context.Context,
		req *ReadMetricsRequest,
	) (*ReadMetricsResponse, error)
	// A snapshot at once, then one every interval.
	WatchMetrics(
		ctx context.Context,
		req *WatchMetricsRequest,
	) (<-chan *WatchMetricsResponse, error)
}

// UnimplementedMetricsFrontendService ...
type UnimplementedMetricsFrontendService struct{}

func (s *UnimplementedMetricsFrontendService) ReadMetrics(
	ctx context.Context,
	req *ReadMetricsRequest,
) (*ReadMetricsResponse, error) {
	return nil, rpc.ErrNotImplemented
}

func (s *UnimplementedMetricsFrontendService) WatchMetrics(
	ctx context.Context,
	req *WatchMetricsRequest,
) (<-chan *WatchMetricsResponse, error) {
	return nil, rpc.ErrNotImplemented
}

var _ MetricsFrontendService = (*UnimplementedMetricsFrontendService)(nil)

// MetricsFrontendClient ...
type MetricsFrontendClient struct {
	client rpc.Caller
}

// NewMetricsFrontendClient ...
func NewMetricsFrontendClient(client rpc.Caller) *MetricsFrontendClient {
	return &MetricsFrontendClient{client}
}

// ReadMetrics ...
func (c *MetricsFrontendClient) ReadMetrics(
	ctx context.Context,
	req *ReadMetricsRequest,
	res *ReadMetricsResponse,
) error {
	return c.client.CallUnary(ctx, "strims.metrics.v1.MetricsFrontend.ReadMetrics", req, res)
}

// A snapshot at once, then one every interval.
func (c *MetricsFrontendClient) WatchMetrics(
	ctx context.Context,
	req *WatchMetricsRequest,
	res chan *WatchMetricsResponse,
) error {
	return c.client.CallStreaming(ctx, "strims.metrics.v1.MetricsFrontend.WatchMetrics", req, res)
}
