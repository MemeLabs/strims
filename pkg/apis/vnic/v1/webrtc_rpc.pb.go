// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package vnicv1

import (
	"context"

	"github.com/MemeLabs/protobuf/pkg/rpc"
)

// RegisterWebRTCFrontendService ...
func RegisterWebRTCFrontendService(host rpc.ServiceRegistry, service WebRTCFrontendService) {
	host.RegisterMethod("strims.vnic.v1.WebRTCFrontend.GetListen", service.GetListen)
	host.RegisterMethod("strims.vnic.v1.WebRTCFrontend.SetListen", service.SetListen)
}

// The running node's WebRTC interface.
type WebRTCFrontendService interface {
	GetListen(
		ctx context.Context,
		req *GetWebRTCListenRequest,
	) (*GetWebRTCListenResponse, error)
	SetListen(
		ctx context.Context,
		req *SetWebRTCListenRequest,
	) (*SetWebRTCListenResponse, error)
}

// UnimplementedWebRTCFrontendService ...
type UnimplementedWebRTCFrontendService struct{}

func (s *UnimplementedWebRTCFrontendService) GetListen(
	ctx context.Context,
	req *GetWebRTCListenRequest,
) (*GetWebRTCListenResponse, error) {
	return nil, rpc.ErrNotImplemented
}

func (s *UnimplementedWebRTCFrontendService) SetListen(
	ctx context.Context,
	req *SetWebRTCListenRequest,
) (*SetWebRTCListenResponse, error) {
	return nil, rpc.ErrNotImplemented
}

var _ WebRTCFrontendService = (*UnimplementedWebRTCFrontendService)(nil)

// WebRTCFrontendClient ...
type WebRTCFrontendClient struct {
	client rpc.Caller
}

// NewWebRTCFrontendClient ...
func NewWebRTCFrontendClient(client rpc.Caller) *WebRTCFrontendClient {
	return &WebRTCFrontendClient{client}
}

// GetListen ...
func (c *WebRTCFrontendClient) GetListen(
	ctx context.Context,
	req *GetWebRTCListenRequest,
	res *GetWebRTCListenResponse,
) error {
	return c.client.CallUnary(ctx, "strims.vnic.v1.WebRTCFrontend.GetListen", req, res)
}

// SetListen ...
func (c *WebRTCFrontendClient) SetListen(
	ctx context.Context,
	req *SetWebRTCListenRequest,
	res *SetWebRTCListenResponse,
) error {
	return c.client.CallUnary(ctx, "strims.vnic.v1.WebRTCFrontend.SetListen", req, res)
}
