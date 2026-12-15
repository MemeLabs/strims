// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//go:build live

package ovh

import (
	"context"
	"encoding/json"
	"regexp"
	"slices"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
)

// liveVPSMarket records endpoint's VPS market. Its routes are public: the
// account's credentials aren't needed.
func liveVPSMarket(t *testing.T, endpoint, cassette string) {
	rec := cloudtest.Record(t, cassette, &cloudtest.Scrubber{
		Bodies: map[*regexp.Regexp]func(json.RawMessage) json.RawMessage{
			regexp.MustCompile(`/order/catalog/public/vps`): trimVPSCatalog,
		},
	})
	v, err := NewVPS("vps", VPSConfig{Endpoint: endpoint, ClientID: replayConfig.ClientID, ClientSecret: replayConfig.ClientSecret}, rec.Client())
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	if _, err := v.Catalog(ctx); err != nil {
		t.Fatal(err)
	}
	if _, err := v.Availability(ctx); err != nil {
		t.Fatal(err)
	}
}

// vpsBodies trim the recordings' large bodies to what the driver reads.
var vpsBodies = map[*regexp.Regexp]func(json.RawMessage) json.RawMessage{
	regexp.MustCompile(`/order/catalog/public/vps`):   trimVPSCatalog,
	regexp.MustCompile(`/order/cart/[^/]+/vps$`):      trimCartVPS,
	regexp.MustCompile(`/order/cart/[^/]+/checkout$`): trimCheckout,
}

// trimCartVPS keeps the VPS plans' durations and pricing modes.
func trimCartVPS(b json.RawMessage) json.RawMessage {
	var ps []struct {
		PlanCode string `json:"planCode"`
		Prices   []struct {
			Capacities  []string `json:"capacities"`
			Duration    string   `json:"duration"`
			PricingMode string   `json:"pricingMode"`
		} `json:"prices"`
	}
	if json.Unmarshal(b, &ps) != nil {
		return b
	}
	ps = slices.DeleteFunc(ps, func(p struct {
		PlanCode string `json:"planCode"`
		Prices   []struct {
			Capacities  []string `json:"capacities"`
			Duration    string   `json:"duration"`
			PricingMode string   `json:"pricingMode"`
		} `json:"prices"`
	}) bool {
		return !vpsPlan.MatchString(p.PlanCode)
	})
	out, _ := json.Marshal(ps)
	return out
}

// trimCheckout keeps a quote's prices and lines, and its contracts' names.
func trimCheckout(b json.RawMessage) json.RawMessage {
	var o map[string]json.RawMessage
	if json.Unmarshal(b, &o) != nil {
		return b
	}
	var cs []struct {
		Name string `json:"name"`
	}
	if json.Unmarshal(o["contracts"], &cs) == nil {
		o["contracts"], _ = json.Marshal(cs)
	}
	out, _ := json.Marshal(o)
	return out
}

// trimVPSCatalog keeps what parseMarket reads of the plans it sells.
func trimVPSCatalog(b json.RawMessage) json.RawMessage {
	var c vpsCatalog
	if json.Unmarshal(b, &c) != nil {
		return b
	}
	products, addons := map[string]bool{}, map[string]bool{}
	plans := c.Plans[:0]
	for _, p := range c.Plans {
		if !vpsPlan.MatchString(p.PlanCode) {
			continue
		}
		p.Configurations = slices.DeleteFunc(p.Configurations, func(x struct {
			Name   string   `json:"name"`
			Values []string `json:"values"`
		}) bool {
			return x.Name != "vps_datacenter" && x.Name != "vps_os"
		})
		products[p.Product] = true
		for _, f := range p.AddonFamilies {
			if f.Mandatory {
				for _, a := range f.Addons {
					addons[a] = true
				}
			}
		}
		plans = append(plans, p)
	}
	c.Plans = plans
	c.Products = slices.DeleteFunc(c.Products, func(p struct {
		Name  string `json:"name"`
		Blobs struct {
			Technical vpsSpecs `json:"technical"`
		} `json:"blobs"`
	}) bool {
		return !products[p.Name]
	})
	c.Addons = slices.DeleteFunc(c.Addons, func(a struct {
		PlanCode string       `json:"planCode"`
		Pricings []vpsPricing `json:"pricings"`
	}) bool {
		return !addons[a.PlanCode]
	})
	out, _ := json.Marshal(c)
	return out
}

func TestLiveVPSMarketUS(t *testing.T) { liveVPSMarket(t, "ovh-us", "testdata/vps_market_us.json") }
func TestLiveVPSMarketCA(t *testing.T) { liveVPSMarket(t, "ovh-ca", "testdata/vps_market_ca.json") }

// TestLiveVPSNodes runs the market checks against the account
// $STRIMS_CLOUD_PROVIDER names, unrecorded.
func TestLiveVPSNodes(t *testing.T) {
	name, entry := cloudtest.LiveEntry(t, "ovh-vps")
	var c VPSConfig
	if err := cloud.DecodeEntry(entry, &c); err != nil {
		t.Fatal(err)
	}
	p, err := NewVPS(name, c, nil)
	if err != nil {
		t.Fatal(err)
	}
	cloudtest.Market(t, p)
}

// TestLiveVPSLifecycle buys vpsSpec's VPS on the account
// $STRIMS_CLOUD_PROVIDER names and cancels it at its month's end, recording
// the calls.
func TestLiveVPSLifecycle(t *testing.T) {
	_, entry := cloudtest.LiveEntry(t, "ovh-vps")
	var c VPSConfig
	if err := cloud.DecodeEntry(entry, &c); err != nil {
		t.Fatal(err)
	}
	rec := cloudtest.Record(t, "testdata/vps_lifecycle.json", &cloudtest.Scrubber{
		Replace: map[string]string{c.ClientID: replayConfig.ClientID, c.ClientSecret: replayConfig.ClientSecret},
		Keys:    []string{"access_token"},
		Keep:    []string{cloudtest.SSHKey},
		Bodies:  vpsBodies,
	})
	v, err := NewVPS("vps", c, rec.Client())
	if err != nil {
		t.Fatal(err)
	}
	cloudtest.Lifecycle(t, v, vpsSpec, cloud.DefaultPoller)
}

// TestLiveVPSQuote fills vpsSpec's cart on the account
// $STRIMS_CLOUD_PROVIDER names and has its checkout quoted, buying
// nothing, recording the calls.
func TestLiveVPSQuote(t *testing.T) {
	_, entry := cloudtest.LiveEntry(t, "ovh-vps")
	var c VPSConfig
	if err := cloud.DecodeEntry(entry, &c); err != nil {
		t.Fatal(err)
	}
	rec := cloudtest.Record(t, "testdata/vps_quote.json", &cloudtest.Scrubber{
		Replace: map[string]string{c.ClientID: replayConfig.ClientID, c.ClientSecret: replayConfig.ClientSecret},
		Keys:    []string{"access_token"},
		Bodies:  vpsBodies,
	})
	v, err := NewVPS("vps", c, rec.Client())
	if err != nil {
		t.Fatal(err)
	}
	q, p, err := dryRun(context.Background(), v, vpsSpec)
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("quote %.2f %s, limit %.2f %s", q.Amount, q.Currency, p.limit.Amount, p.limit.Currency)
}
