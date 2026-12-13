// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package svcapitest serves fake strims-svc APIs for tests.
package svcapitest

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/MemeLabs/protobuf/pkg/rpc"
	"github.com/coder/websocket"
	"go.uber.org/zap"

	"github.com/MemeLabs/strims/infra/pkg/svcapi"
)

// Serve serves an API at the returned ws:// URL until t ends. Each
// connection gets its own registry, which register fills.
func Serve(t testing.TB, register func(rpc.ServiceRegistry)) string {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	s := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		c.SetReadLimit(svcapi.MaxMessageBytes)
		server := rpc.NewServer(zap.NewNop(), &rpc.RWDialer{ReadWriter: svcapi.Stream(c), MaxMessageBytes: svcapi.MaxMessageBytes})
		register(server)
		server.Listen(ctx)
	}))
	t.Cleanup(func() {
		cancel()
		s.Close()
	})
	return "ws" + strings.TrimPrefix(s.URL, "http") + "/api"
}
