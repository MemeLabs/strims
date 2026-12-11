// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//go:build live

package hetzner

import (
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
	"github.com/hetznercloud/hcloud-go/v2/hcloud"
)

func live(t *testing.T, cassette string) *Provider {
	_, entry := cloudtest.LiveEntry(t, "hetzner")
	var c struct {
		cloud.Common `yaml:",inline"`
		APIToken     string `yaml:"api_token"`
	}
	if err := cloud.DecodeEntry(entry, &c); err != nil {
		t.Fatal(err)
	}
	rec := cloudtest.Record(t, cassette, &cloudtest.Scrubber{
		Keys: []string{"public_key", "root_password", "dns_ptr"},
		Keep: []string{cloudtest.SSHKey},
	})
	return New("hetzner", nil, hcloud.WithToken(c.APIToken), hcloud.WithHTTPClient(rec.Client()))
}

func TestLiveMarket(t *testing.T) {
	cloudtest.Market(t, live(t, "testdata/market.json"))
}

func TestLiveLifecycle(t *testing.T) {
	cloudtest.Lifecycle(t, live(t, "testdata/lifecycle.json"), lifecycleSpec, cloud.DefaultPoller)
}
