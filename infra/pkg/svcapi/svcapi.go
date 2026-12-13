// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package svcapi dials strims-svc's frontend API: binary WebSocket
// messages, each one length-delimited rpc call.
package svcapi

import (
	"context"
	"errors"
	"fmt"
	"net"

	"github.com/MemeLabs/protobuf/pkg/rpc"
	"github.com/coder/websocket"
	"go.uber.org/zap"

	"github.com/MemeLabs/strims/pkg/apis"
)

// MaxMessageBytes is the largest message the service sends: a 10 MiB
// call and its length.
const MaxMessageBytes = 10<<20 + 10

// Dial connects to the API at url, a ws:// or wss:// URL ending in the
// API's path. A connection serves only AuthFrontend until it signs in.
func Dial(ctx context.Context, url string) (*apis.FrontendClient, error) {
	c, _, err := websocket.Dial(ctx, url, nil)
	if err != nil {
		return nil, fmt.Errorf("svcapi: dialing %s: %w", url, err)
	}
	c.SetReadLimit(MaxMessageBytes)
	client, err := rpc.NewClient(zap.NewNop(), &rpc.RWDialer{ReadWriter: Stream(c), MaxMessageBytes: MaxMessageBytes})
	if err != nil {
		c.CloseNow()
		return nil, fmt.Errorf("svcapi: %s: %w", url, err)
	}
	return apis.NewFrontendClient(client), nil
}

// Stream is c's messages as a byte stream: each write one binary message,
// reads their bytes in order.
func Stream(c *websocket.Conn) net.Conn {
	return websocket.NetConn(context.Background(), c, websocket.MessageBinary)
}

// Code is err's rpc error code, 0 for none.
func Code(err error) int32 {
	return rpc.ErrorCode(err)
}

// Is reports whether err is an rpc error with code.
func Is[T ~int32](err error, code T) bool {
	return err != nil && Code(err) == int32(code)
}

// Closed reports whether err is a call's failure because its connection
// closed.
func Closed(err error) bool {
	return errors.Is(err, rpc.ErrTransportClosed)
}
