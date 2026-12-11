// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//go:build live

package vultr

import (
	"encoding/json"
	"regexp"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
)

func live(t *testing.T, cassette string) *Provider {
	_, entry := cloudtest.LiveEntry(t, "vultr")
	var c struct {
		cloud.Common `yaml:",inline"`
		APIKey       string `yaml:"api_key"`
	}
	if err := cloud.DecodeEntry(entry, &c); err != nil {
		t.Fatal(err)
	}
	rec := cloudtest.Record(t, cassette, &cloudtest.Scrubber{
		Keys:    []string{"ssh_key", "default_password", "kvm"},
		Keep:    []string{cloudtest.SSHKey},
		Replace: map[string]string{c.APIKey: "API_KEY"},
		Bodies: map[*regexp.Regexp]func(json.RawMessage) json.RawMessage{
			regexp.MustCompile(`/v2/account$`): func(json.RawMessage) json.RawMessage {
				return json.RawMessage(`{"account":{"balance":-10,"pending_charges":1.25}}`)
			},
		},
	})
	return New("vultr", c.APIKey, nil, rec.Client())
}

func TestLiveMarket(t *testing.T) {
	cloudtest.Market(t, live(t, "testdata/market.json"))
}

func TestLiveLifecycle(t *testing.T) {
	cloudtest.Lifecycle(t, live(t, "testdata/lifecycle.json"), lifecycleSpec, cloud.DefaultPoller)
}
