// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud_test

import (
	"context"
	"errors"
	"fmt"
	"math"
	"os"
	"path"
	"path/filepath"
	"reflect"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
	"gopkg.in/yaml.v3"
)

func eur(a float64) cloud.Money { return cloud.Money{Amount: a, Currency: "EUR"} }

func TestMonthlyCost(t *testing.T) {
	hourly := cloud.Term{Name: "hourly", Rate: eur(0.01), Increment: time.Hour, Cap: &cloud.Money{Amount: 5, Currency: "EUR"}}
	monthly := cloud.Term{Name: "monthly", Rate: eur(4), Increment: cloud.Month, Commitment: cloud.Month}
	metal := cloud.Term{Name: "metal", Rate: eur(40), Increment: cloud.Month, Commitment: 12 * cloud.Month, Setup: eur(120)}
	metered := cloud.Traffic{Metered: true, Pool: cloud.PoolNode, Included: 1e12, OveragePerGB: eur(0.001)}
	// 100 Mbit/s for a Month is 32.85 TB.
	const month100 = 100e6 / 8 * 730 * 3600

	for _, tc := range []struct {
		name string
		o    cloud.Offer
		t    cloud.Term
		l    cloud.Load
		want float64
	}{
		{"hourly capped", cloud.Offer{}, hourly, cloud.Load{}, 5},
		{"hourly uncapped", cloud.Offer{}, cloud.Term{Rate: eur(0.001), Increment: time.Hour}, cloud.Load{}, 0.73},
		{"monthly", cloud.Offer{}, monthly, cloud.Load{}, 4},
		{"setup amortized", cloud.Offer{}, metal, cloud.Load{}, 50},
		{"ipv4", cloud.Offer{IPv4: &cloud.Money{Amount: 0.5, Currency: "EUR"}}, monthly, cloud.Load{}, 4.5},
		{"ipv6 only", cloud.Offer{IPv4: &cloud.Money{Amount: 0.5, Currency: "EUR"}}, monthly, cloud.Load{IPv6Only: true}, 4},
		{"unmetered", cloud.Offer{}, monthly, cloud.Load{EgressMbps: 100}, 4},
		{"overage", cloud.Offer{Traffic: metered}, monthly, cloud.Load{EgressMbps: 100}, 4 + (month100-1e12)/1e9*0.001},
		{"headroom", cloud.Offer{Traffic: metered}, monthly, cloud.Load{EgressMbps: 100, Headroom: month100}, 4},
	} {
		got, err := cloud.MonthlyCost(tc.o, tc.t, tc.l)
		if err != nil || got.Currency != "EUR" || math.Abs(got.Amount-tc.want) > 1e-9 {
			t.Errorf("%s: MonthlyCost = %v, %v; want %f EUR", tc.name, got, err, tc.want)
		}
	}

	o := cloud.Offer{Traffic: cloud.Traffic{Metered: true, Included: 0, OveragePerGB: cloud.Money{Amount: 0.01, Currency: "USD"}}}
	if _, err := cloud.MonthlyCost(o, monthly, cloud.Load{EgressMbps: 1}); err == nil {
		t.Error("MonthlyCost mixed currencies without error")
	}
	if _, err := cloud.MonthlyCost(o, cloud.Term{Name: "x"}, cloud.Load{}); err == nil {
		t.Error("MonthlyCost without an increment without error")
	}
}

func TestCost(t *testing.T) {
	ip := &cloud.Money{Amount: 0.5, Currency: "EUR"}
	hourly := cloud.Term{Name: "hourly", Rate: eur(0.01), Increment: time.Hour, Commitment: time.Hour, Cap: &cloud.Money{Amount: 5, Currency: "EUR"}}
	monthly := cloud.Term{Name: "monthly", Rate: eur(4), Increment: cloud.Month, Commitment: cloud.Month}
	metered := cloud.Traffic{Metered: true, Pool: cloud.PoolNode, Included: 1e12, OveragePerGB: eur(0.001)}
	const half100 = 100e6 / 8 * 365 * 3600

	for _, tc := range []struct {
		name string
		o    cloud.Offer
		t    cloud.Term
		d    time.Duration
		l    cloud.Load
		want float64
	}{
		{"hourly", cloud.Offer{}, hourly, 100 * time.Hour, cloud.Load{}, 1},
		{"hourly started increment", cloud.Offer{}, hourly, 90*time.Minute + time.Second, cloud.Load{}, 0.02},
		{"hourly past its cap", cloud.Offer{}, hourly, 600 * time.Hour, cloud.Load{}, 5},
		{"monthly for an hour", cloud.Offer{}, monthly, time.Hour, cloud.Load{}, 4},
		{"past a month", cloud.Offer{}, monthly, 2 * cloud.Month, cloud.Load{}, 4},
		{"ipv4 while it exists", cloud.Offer{IPv4: ip}, hourly, cloud.Month / 2, cloud.Load{}, 3.65 + 0.25},
		{"ipv4 through the commitment", cloud.Offer{IPv4: ip}, monthly, time.Hour, cloud.Load{}, 4.5},
		{"traffic while it runs", cloud.Offer{Traffic: metered}, monthly, cloud.Month / 2, cloud.Load{EgressMbps: 100}, 4 + (half100-1e12)/1e9*0.001},
	} {
		got, err := cloud.Cost(tc.o, tc.t, tc.d, tc.l)
		if err != nil || got.Currency != "EUR" || math.Abs(got.Amount-tc.want) > 1e-9 {
			t.Errorf("%s: Cost = %v, %v; want %f EUR", tc.name, got, err, tc.want)
		}
	}
}

func TestFX(t *testing.T) {
	fx := cloud.FX{Base: "USD", Rates: map[string]float64{"EUR": 1.2}}
	if m, err := fx.Convert(eur(10)); err != nil || m != (cloud.Money{Amount: 12, Currency: "USD"}) {
		t.Errorf("Convert = %v, %v", m, err)
	}
	if _, err := fx.Convert(cloud.Money{Amount: 1, Currency: "CAD"}); err == nil {
		t.Error("Convert without a rate without error")
	}
}

// countingFake counts its catalog and usage reads; its creates fail with
// createErr if set.
type countingFake struct {
	*cloudtest.Fake
	catalogs, usages int
	createErr        error
}

func (c *countingFake) Create(ctx context.Context, spec cloud.NodeSpec) (*cloud.Node, error) {
	if c.createErr != nil {
		return nil, c.createErr
	}
	return c.Fake.Create(ctx, spec)
}

func (c *countingFake) Catalog(ctx context.Context) (*cloud.Catalog, error) {
	c.catalogs++
	return c.Fake.Catalog(ctx)
}

func (c *countingFake) Usage(ctx context.Context) (*cloud.Usage, error) {
	c.usages++
	return c.Fake.Usage(ctx)
}

func TestCached(t *testing.T) {
	ctx := context.Background()
	f := &countingFake{Fake: cloudtest.NewFake("fake")}
	p := cloud.Cached(f, cloud.TTLs{Catalog: time.Hour, Usage: time.Hour})
	for range 3 {
		p.Catalog(ctx)
		p.Usage(ctx)
	}
	if f.catalogs != 1 || f.usages != 1 {
		t.Errorf("fetched %d catalogs and %d usages, want 1 each", f.catalogs, f.usages)
	}
	n, err := p.Create(ctx, cloud.NodeSpec{Name: "a", Location: "fra", Plan: "small"})
	if err != nil {
		t.Fatal(err)
	}
	u, _ := p.Usage(ctx)
	if f.usages != 2 || len(u.Pools) != 1 || u.Pools[0].Node != n.ID {
		t.Errorf("Usage after Create = %+v after %d fetches", u, f.usages)
	}
	// Only a price change drops the catalog.
	for _, tc := range []struct {
		err      error
		catalogs int
	}{{errors.New("timeout"), 1}, {fmt.Errorf("quote: %w", cloud.ErrPriceChanged), 2}} {
		f.createErr = tc.err
		p.Create(ctx, cloud.NodeSpec{Name: "b", Location: "fra", Plan: "small"})
		p.Catalog(ctx)
		if f.catalogs != tc.catalogs {
			t.Errorf("after a create failing with %v: %d catalog fetches, want %d", tc.err, f.catalogs, tc.catalogs)
		}
	}
	f.createErr = nil
	cloudtest.Market(t, p)
}

func TestCalibrated(t *testing.T) {
	cal := cloud.Calibration{cloudtest.FakeVendor: {
		"small": {EgressMbps: 200, LeadTimeP50: time.Minute},
		"*":     {EgressMbps: 900},
	}}
	c, err := cloud.Calibrated(cloudtest.NewFake("fake"), cal).Catalog(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	for _, p := range c.Plans {
		if want := map[string]float64{"small": 200, "large": 900}[p.ID]; p.EgressMbps != want {
			t.Errorf("plan %s egress %v, want %v", p.ID, p.EgressMbps, want)
		}
	}
	for _, o := range c.Offers {
		if (o.LeadTime.P50 == time.Minute) != (o.Plan == "small") {
			t.Errorf("offer %s at %s lead time %+v", o.Plan, o.Location, o.LeadTime)
		}
	}
	ambiguous := cloud.Calibration{cloudtest.FakeVendor: {"l*": {EgressMbps: 1}, "*e": {EgressMbps: 2}}}
	if _, err := cloud.Calibrated(cloudtest.NewFake("fake"), ambiguous).Catalog(context.Background()); err == nil {
		t.Error("a plan matching two patterns calibrated")
	}
	for v, plan := range map[cloud.Vendor]string{cloud.Hetzner: "cpx32", cloud.Vultr: "vhp-4c-8gb-amd"} {
		n := 0
		for pat, m := range cloud.DefaultCalibration[v] {
			if ok, _ := path.Match(pat, plan); ok && m.EgressMbps > 0 {
				n++
			}
		}
		if n != 1 {
			t.Errorf("calibration.yaml gives %s %s egress from %d entries, want 1", v, plan, n)
		}
	}
}

func TestConfigQuotas(t *testing.T) {
	f := cloudtest.NewFake("fake")
	ns := []*cloud.Node{{Plan: "small"}, {Plan: "large"}}
	qs := cloud.ConfigQuotas(map[cloud.Resource]int64{
		cloud.ResourceInstances: 10, cloud.ResourceCPUs: 40, cloud.ResourceSharedCPUs: 31, cloud.ResourceDedicatedCPUs: 12, cloud.ResourceMemoryMiB: 1 << 20,
	}, ns, f.Cat.Plans)
	want := []cloud.Quota{
		{Resource: cloud.ResourceInstances, Limit: 10, Used: 2, FromConfig: true},
		{Resource: cloud.ResourceCPUs, Limit: 40, Used: 10, FromConfig: true},
		{Resource: cloud.ResourceSharedCPUs, Limit: 31, Used: 2, FromConfig: true},
		{Resource: cloud.ResourceDedicatedCPUs, Limit: 12, Used: 8, FromConfig: true},
		{Resource: cloud.ResourceMemoryMiB, Limit: 1 << 20, Used: 4096 + 32768, FromConfig: true},
	}
	if len(qs) != len(want) {
		t.Fatalf("ConfigQuotas = %+v", qs)
	}
	if !reflect.DeepEqual(qs, want) {
		t.Errorf("ConfigQuotas = %+v, want %+v", qs, want)
	}
	// The dedicated CPUs left take no large plan; the shared ones a small.
	small, large := f.Cat.Plans[0], f.Cat.Plans[1]
	if !cloud.Fits(qs, small, "l") || cloud.Fits(qs, large, "l") {
		t.Errorf("fits small %v, large %v; want true, false", cloud.Fits(qs, small, "l"), cloud.Fits(qs, large, "l"))
	}
	// A quota of some plans counts only those.
	only := []cloud.Quota{{Location: "l", Resource: cloud.ResourceCPUs, Plans: []string{large.ID}, Limit: int64(large.CPUs) - 1}}
	if !cloud.Fits(only, small, "l") || cloud.Fits(only, large, "l") || !cloud.Fits(only, large, "m") {
		t.Errorf("plans quota fits small %v, large %v, large elsewhere %v; want true, false, true",
			cloud.Fits(only, small, "l"), cloud.Fits(only, large, "l"), cloud.Fits(only, large, "m"))
	}
}

func TestOpen(t *testing.T) {
	type entry struct {
		cloud.Common `yaml:",inline"`
		APIKey       string `yaml:"api_key"`
	}
	var got entry
	cloud.Register("cloudtest", func(name string, e *yaml.Node) (cloud.Provider, error) {
		if err := cloud.DecodeEntry(e, &got); err != nil {
			return nil, err
		}
		return cloudtest.NewFake(name), nil
	})

	dir := t.TempDir()
	write := func(s string) string {
		p := filepath.Join(dir, "infra.yaml")
		if err := os.WriteFile(p, []byte(s), 0o600); err != nil {
			t.Fatal(err)
		}
		return p
	}

	c, err := cloud.LoadConfig(write(`
currency: EUR
fx: {USD: 0.9}
cloud:
  b: {driver: cloudtest, api_key: k, quotas: {instances: 3}}
  a: {driver: cloudtest, api_key: k}
dns:
  root_zone: {driver: cloudflare, zone: example.com}
`))
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := c.DNS["root_zone"]; !ok || len(c.DNS) != 1 {
		t.Errorf("DNS = %v", c.DNS)
	}
	ps, err := cloud.Open(c)
	if err != nil {
		t.Fatal(err)
	}
	if len(ps.List) != 2 || ps.List[0].Name() != "a" || ps.Get("b") == nil || ps.Get("c") != nil || ps.FX.Base != "EUR" || ps.FX.Rates["USD"] != 0.9 {
		t.Errorf("Open = %+v", ps)
	}
	if got.APIKey != "k" || got.Driver != "cloudtest" {
		t.Errorf("entry = %+v", got)
	}

	cats, err := cloud.Gather(context.Background(), ps.List, func(ctx context.Context, p cloud.Provider) (*cloud.Catalog, error) {
		if p.Name() == "b" {
			return nil, errors.New("down")
		}
		return p.Catalog(ctx)
	})
	if len(cats) != 1 || cats["a"] == nil || err == nil || err.Error() != "b: down" {
		t.Errorf("Gather = %v, %v", cats, err)
	}

	if c, err := cloud.LoadConfig(write("cloud:\n  a: {driver: cloudtest, api_kye: k}\n")); err != nil {
		t.Fatal(err)
	} else if _, err := cloud.Open(c); err == nil {
		t.Error("Open with a misspelled key without error")
	}
	if c, err := cloud.LoadConfig(write("cloud:\n  a: {driver: nope}\n")); err != nil {
		t.Fatal(err)
	} else if _, err := cloud.Open(c); err == nil {
		t.Error("Open with an unknown driver without error")
	}
	if _, err := cloud.LoadConfig(write("providers: {}\n")); err == nil {
		t.Error("LoadConfig with a misspelled key without error")
	}
}

func TestWaitRunning(t *testing.T) {
	ctx := context.Background()
	f := cloudtest.NewFake("fake")
	n, _ := f.Create(ctx, cloud.NodeSpec{Name: "a", Location: "fra", Plan: "small"})
	r, _, err := cloud.Poller{}.WaitRunning(ctx, f, n.ID)
	if err != nil || r.State != cloud.StateRunning {
		t.Errorf("WaitRunning = %+v, %v", r, err)
	}
	f.Delete(ctx, n.ID)
	if _, _, err := cloud.WaitRunning(ctx, f, n.ID); !errors.Is(err, cloud.ErrNotFound) {
		t.Errorf("WaitRunning deleted = %v", err)
	}
}
