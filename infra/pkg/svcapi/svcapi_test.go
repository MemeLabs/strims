// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package svcapi_test

import (
	"context"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/MemeLabs/protobuf/pkg/rpc"

	"github.com/MemeLabs/strims/infra/pkg/svcapi"
	"github.com/MemeLabs/strims/infra/pkg/svcapi/svcapitest"
	authv1 "github.com/MemeLabs/strims/pkg/apis/auth/v1"
	authv1errors "github.com/MemeLabs/strims/pkg/apis/auth/v1/errors"
	profilev1 "github.com/MemeLabs/strims/pkg/apis/profile/v1"
)

type auth struct {
	authv1.UnimplementedAuthFrontendService
}

func (*auth) SignIn(_ context.Context, req *authv1.SignInRequest) (*authv1.SignInResponse, error) {
	p := req.GetPassword()
	if p.GetPassword() != "pw" {
		return nil, rpc.WrapError(errors.New("missing credentials"), authv1errors.ErrorCode_MISSING_CREDENTIALS)
	}
	// A name past the client library's default message limit.
	return &authv1.SignInResponse{Profile: &profilev1.Profile{Name: p.Name + strings.Repeat("x", 1<<20)}}, nil
}

func TestCallsAndErrors(t *testing.T) {
	url := svcapitest.Serve(t, func(r rpc.ServiceRegistry) { authv1.RegisterAuthFrontendService(r, &auth{}) })
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	c, err := svcapi.Dial(ctx, url)
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	res := &authv1.SignInResponse{}
	req := &authv1.SignInRequest{Credentials: &authv1.SignInRequest_Password_{Password: &authv1.SignInRequest_Password{Name: "fleet", Password: "pw"}}}
	if err := c.Auth.SignIn(ctx, req, res); err != nil {
		t.Fatal(err)
	}
	if n := res.GetProfile().GetName(); !strings.HasPrefix(n, "fleet") || len(n) != 5+1<<20 {
		t.Errorf("profile name of %d bytes", len(n))
	}
	req.GetPassword().Password = "wrong"
	err = c.Auth.SignIn(ctx, req, res)
	if !svcapi.Is(err, authv1errors.ErrorCode_MISSING_CREDENTIALS) {
		t.Errorf("wrong password: %v, code %d", err, svcapi.Code(err))
	}
}
