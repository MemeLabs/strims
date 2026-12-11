// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//go:build live

package ovh

import (
	"context"
	"encoding/json"
	"regexp"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
)

// gpu matches GPU flavors' plan codes and names, which recordings leave out.
var gpu = regexp.MustCompile(`^(a10|a100|h100|h200|l4|l40s|rtx5000|t1|t2)-`)

func live(t *testing.T, provider, cassette string) *Provider {
	t.Setenv("STRIMS_CLOUD_PROVIDER", provider)
	_, entry := cloudtest.LiveEntry(t, "ovh")
	var c Config
	if err := cloud.DecodeEntry(entry, &c); err != nil {
		t.Fatal(err)
	}
	if c.ProjectID == "" {
		plain, err := New("ovh", c, nil)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := plain.projectPath(context.Background()); err != nil {
			t.Fatal(err)
		}
		c.ProjectID = plain.project
	}
	rec := cloudtest.Record(t, cassette, &cloudtest.Scrubber{
		Replace: map[string]string{
			c.ClientID:     replayConfig.ClientID,
			c.ClientSecret: replayConfig.ClientSecret,
			c.ProjectID:    replayProject,
		},
		Keys: []string{"access_token", "publicKey", "rescuePassword"},
		Keep: []string{cloudtest.SSHKey},
		Bodies: map[*regexp.Regexp]func(json.RawMessage) json.RawMessage{
			regexp.MustCompile(`/order/catalog/public/cloud`): trimCatalog,
			regexp.MustCompile(`/flavor(\?|$)`):               trimFlavors,
		},
	})
	c.ProjectID = ""
	p, err := New("ovh", c, rec.Client())
	if err != nil {
		t.Fatal(err)
	}
	return p
}

var (
	kept      = regexp.MustCompile(`^(bandwidth_instance_out|publicip\.ip)\.`)
	localZone = regexp.MustCompile(`LZ`)
)

func trimCatalog(b json.RawMessage) json.RawMessage {
	var c struct {
		Locale json.RawMessage `json:"locale"`
		Addons []struct {
			PlanCode string `json:"planCode"`
			Product  string `json:"product"`
			Pricings []struct {
				Price      int64           `json:"price"`
				Capacities []string        `json:"capacities"`
				Quantity   json.RawMessage `json:"quantity"`
			} `json:"pricings"`
		} `json:"addons"`
	}
	if json.Unmarshal(b, &c) != nil {
		return b
	}
	addons := c.Addons[:0]
	for _, a := range c.Addons {
		instance := a.Product == "publiccloud-instance" && !gpu.MatchString(a.PlanCode) && !localZone.MatchString(a.PlanCode)
		if instance || kept.MatchString(a.PlanCode) {
			addons = append(addons, a)
		}
	}
	c.Addons = addons
	out, _ := json.Marshal(c)
	return out
}

func trimFlavors(b json.RawMessage) json.RawMessage {
	var fs []map[string]any
	if json.Unmarshal(b, &fs) != nil {
		return b
	}
	out := fs[:0]
	for _, f := range fs {
		if name, _ := f["name"].(string); f["osType"] == "linux" && !gpu.MatchString(name) {
			for _, k := range []string{"capabilities", "inboundBandwidth", "quota", "type"} {
				delete(f, k)
			}
			out = append(out, f)
		}
	}
	r, _ := json.Marshal(out)
	return r
}

func TestLiveMarketUS(t *testing.T) {
	cloudtest.Market(t, live(t, "ovh_us", "testdata/market_us.json"))
}

func TestLiveMarketCA(t *testing.T) {
	cloudtest.Market(t, live(t, "ovh_ca", "testdata/market_ca.json"))
}

func TestLiveLifecycle(t *testing.T) {
	cloudtest.Lifecycle(t, live(t, "ovh_us", "testdata/lifecycle.json"), lifecycleSpec, cloud.DefaultPoller)
}
