// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package vultr

import (
	"context"
	"errors"
	"maps"
	"math"
	"net/http"
	"net/netip"
	"os"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
	"github.com/vultr/govultr/v3"
)

var lifecycleSpec = cloudtest.LifecycleSpec("ewr", "vc2-1c-1gb")

// now is late in the month the nodes cassette's instances were made in.
var now = time.Date(2026, 11, 29, 12, 30, 0, 0, time.UTC)

func replay(t *testing.T, cassette string) (*Provider, *cloudtest.Player) {
	pl := cloudtest.Replay(t, cassette)
	p := New("vultr", "test", nil, pl.Client())
	p.now = func() time.Time { return now }
	return p, pl
}

func usd(a float64) cloud.Money { return cloud.Money{Amount: a, Currency: "USD"} }

func TestMarket(t *testing.T) {
	p, _ := replay(t, "testdata/market.json")
	cloudtest.Market(t, p)

	c, err := p.Catalog(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	var found int
	for _, l := range c.Locations {
		if l.ID == "ewr" {
			found++
			if l.Country != "US" || l.City != "New Jersey" || l.Zone != "ewr" || math.Abs(l.Lat-40.55) > 0.01 || math.Abs(l.Lng+74.46) > 0.01 {
				t.Errorf("ewr = %+v", l)
			}
		}
	}
	for _, pl := range c.Plans {
		switch pl.ID {
		case "vc2-1c-1gb":
			found++
			if pl != (cloud.Plan{ID: "vc2-1c-1gb", Kind: cloud.KindCloud, CPUs: 1, Arch: "amd64", MemoryMiB: 1024, DiskGB: 25}) {
				t.Errorf("vc2-1c-1gb = %+v", pl)
			}
		case "voc-c-1c-2gb-25s-amd":
			if !pl.DedicatedCPU {
				t.Errorf("%s isn't dedicated", pl.ID)
			}
		case "vx1-c-2c-4g":
			if pl.NICMbps != 15000 {
				t.Errorf("%s NIC %d Mbps, want its link speed, 15000", pl.ID, pl.NICMbps)
			}
		case "vcg-a16-6c-60g-16vram":
			t.Errorf("GPU plan %s in catalog", pl.ID)
		}
	}
	for _, o := range c.Offers {
		if o.Plan != "vc2-1c-1gb" || o.Location != "ewr" && o.Location != "sao" {
			continue
		}
		found++
		rate, capped := 0.007, 5.0
		if o.Location == "sao" {
			rate, capped = 0.01, 7.5
		}
		tm := o.Terms[0]
		if len(o.Terms) != 1 || tm.Name != "hourly" || tm.Rate != usd(rate) || *tm.Cap != usd(capped) || tm.Increment != time.Hour {
			t.Errorf("vc2-1c-1gb at %s terms = %+v", o.Location, o.Terms)
		}
		want := cloud.Traffic{Metered: true, Pool: cloud.PoolAccount, Included: 1024 << 30, Prorated: true, OveragePerGB: usd(0.01 * 1e9 / (1 << 30))}
		if o.Traffic != want || o.IPv4 != nil {
			t.Errorf("vc2-1c-1gb at %s traffic = %+v, IPv4 %v", o.Location, o.Traffic, o.IPv4)
		}
	}
	if found != 4 {
		t.Errorf("found %d of ewr, vc2-1c-1gb and its offers at ewr and sao", found)
	}

	a, err := p.Availability(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	orderable := map[cloud.PlanAt]bool{}
	for _, at := range a.Orderable {
		orderable[at] = true
	}
	if !orderable[cloud.PlanAt{Plan: "vc2-1c-1gb", Location: "ewr"}] || orderable[cloud.PlanAt{Plan: "vbm-6c-32gb", Location: "ewr"}] {
		t.Errorf("orderable at ewr: vc2-1c-1gb %v, bare metal %v; want the first only",
			orderable[cloud.PlanAt{Plan: "vc2-1c-1gb", Location: "ewr"}], orderable[cloud.PlanAt{Plan: "vbm-6c-32gb", Location: "ewr"}])
	}

	u, err := p.Usage(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if len(u.Pools) != 1 || u.Pools[0].Scope != cloud.PoolAccount || u.Pools[0].Included != 2048<<30 {
		t.Errorf("pools = %+v", u.Pools)
	}
	if *u.Accrued != usd(1.25) || *u.Balance != usd(10) {
		t.Errorf("accrued %v, balance %v", u.Accrued, u.Balance)
	}
}

func TestLifecycle(t *testing.T) {
	if _, err := os.Stat("testdata/lifecycle.json"); err != nil {
		t.Skip("no lifecycle cassette: record one with go test -tags live -run TestLiveLifecycle")
	}
	p, _ := replay(t, "testdata/lifecycle.json")
	cloudtest.Lifecycle(t, p, lifecycleSpec, cloud.Poller{})
}

func TestNodes(t *testing.T) {
	ctx := context.Background()
	p, pl := replay(t, "testdata/nodes.json")
	ns, err := p.List(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(ns) != 2 {
		t.Fatalf("List = %d nodes", len(ns))
	}
	core, relay := ns[0], ns[1]
	created := time.Date(2026, 11, 2, 10, 20, 0, 0, time.UTC)
	if core.ID != "11111111-1111-4111-8111-111111111111" || core.Name != "core" || core.Managed || !maps.Equal(core.Labels, map[string]string{"role": "core"}) ||
		core.State != cloud.StateRunning || core.Location != "ewr" || core.Plan != "vc2-1c-1gb" || core.Provider != "vultr" || !core.CreatedAt.Equal(created) || core.Term != "hourly" {
		t.Errorf("core = %+v", core)
	}
	if core.IPv4[0] != netip.MustParseAddr("203.0.113.1") || core.IPv6[0] != netip.MustParseAddr("2001:db8:0:1::1") {
		t.Errorf("core addresses = %v %v", core.IPv4, core.IPv6)
	}
	// 651 started hours at 0.007 stay under the 5.00 cap.
	if want := time.Date(2026, 11, 29, 13, 20, 0, 0, time.UTC); !core.PaidThrough.Equal(want) {
		t.Errorf("core PaidThrough = %s, want %s", core.PaidThrough, want)
	}
	if !relay.Managed || !maps.Equal(relay.Labels, map[string]string{"role": "relay"}) || relay.State != cloud.StateProvisioning ||
		!relay.PaidThrough.Equal(time.Date(2026, 11, 29, 13, 10, 0, 0, time.UTC)) {
		t.Errorf("relay = %+v", relay)
	}

	if err := p.Delete(ctx, core.ID); !errors.Is(err, cloud.ErrUnmanaged) {
		t.Errorf("Delete unmanaged = %v", err)
	}
	if _, err := p.SetLabels(ctx, core.ID, nil); !errors.Is(err, cloud.ErrUnmanaged) {
		t.Errorf("SetLabels unmanaged = %v", err)
	}
	if _, err := p.Get(ctx, "missing"); !errors.Is(err, cloud.ErrNotFound) {
		t.Errorf("Get missing = %v", err)
	}
	for _, r := range pl.Requests {
		if r.Method != http.MethodGet {
			t.Errorf("sent %s %s", r.Method, r.URL)
		}
	}

	u, err := p.Usage(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if !u.PeriodStart.Equal(time.Date(2026, 11, 1, 0, 0, 0, 0, time.UTC)) || !u.PeriodEnd.Equal(time.Date(2026, 12, 1, 0, 0, 0, 0, time.UTC)) {
		t.Errorf("period %s..%s", u.PeriodStart, u.PeriodEnd)
	}
	wantPool := cloud.TrafficPool{Scope: cloud.PoolAccount, Included: (1536 + 2048) << 30, Used: 3000 << 30, OveragePerGB: usd(0.01 * 1e9 / (1 << 30))}
	if len(u.Pools) != 1 || u.Pools[0] != wantPool {
		t.Errorf("pools = %+v", u.Pools)
	}
	if len(u.Nodes) != 2 || u.Nodes[0] != (cloud.NodeUsage{Node: core.ID, EgressBytes: 3000, IngressBytes: 150}) || u.Nodes[1] != (cloud.NodeUsage{Node: relay.ID}) {
		t.Errorf("node usage = %+v", u.Nodes)
	}
	if *u.Accrued != usd(1.25) || *u.Balance != usd(10) {
		t.Errorf("accrued %v, balance %v", u.Accrued, u.Balance)
	}
}

func TestPaidThrough(t *testing.T) {
	pr := price{HourlyCost: 1, MonthlyCost: 100}
	created := time.Date(2026, 11, 2, 10, 20, 0, 0, time.UTC)
	for _, tc := range []struct{ now, want time.Time }{
		{created, time.Date(2026, 11, 2, 11, 20, 0, 0, time.UTC)},
		{time.Date(2026, 11, 2, 12, 5, 0, 0, time.UTC), time.Date(2026, 11, 2, 12, 20, 0, 0, time.UTC)},
		{time.Date(2026, 11, 6, 13, 0, 0, 0, time.UTC), time.Date(2026, 11, 6, 13, 20, 0, 0, time.UTC)},
		{time.Date(2026, 11, 6, 14, 0, 0, 0, time.UTC), time.Date(2026, 12, 1, 0, 0, 0, 0, time.UTC)},
	} {
		if got := paidThrough(created, pr, tc.now); !got.Equal(tc.want) {
			t.Errorf("paidThrough at %s = %s, want %s", tc.now, got, tc.want)
		}
	}
	if got := paidThrough(created, price{}, created); !got.Equal(created.Add(time.Hour)) {
		t.Errorf("paidThrough without a price = %s", got)
	}
}

func TestState(t *testing.T) {
	for _, tc := range []struct {
		status, power, server string
		want                  cloud.State
	}{
		{"pending", "stopped", "none", cloud.StateProvisioning},
		{"active", "running", "installingbooting", cloud.StateProvisioning},
		{"active", "running", "ok", cloud.StateRunning},
		{"active", "stopped", "ok", cloud.StateStopped},
		{"suspended", "stopped", "ok", cloud.StateStopped},
		{"resizing", "running", "ok", cloud.StateProvisioning},
		{"", "", "", cloud.StateUnknown},
	} {
		if got := state(&govultr.Instance{Status: tc.status, PowerStatus: tc.power, ServerStatus: tc.server}); got != tc.want {
			t.Errorf("state(%s, %s, %s) = %s, want %s", tc.status, tc.power, tc.server, got, tc.want)
		}
	}
}

func TestWrap(t *testing.T) {
	for _, tc := range []struct {
		e    apiError
		want error
	}{
		{apiError{Status: 404, Message: "Invalid instance-id."}, cloud.ErrNotFound},
		{apiError{Status: 429, Message: "Rate limit reached"}, cloud.ErrRateLimited},
		{apiError{Status: 400, Message: "You have reached the maximum instance limit"}, cloud.ErrQuota},
		{apiError{Status: 400, Message: "Plan is not available in the selected region"}, cloud.ErrSoldOut},
	} {
		if err := wrap(&tc.e); !errors.Is(err, tc.want) {
			t.Errorf("wrap(%+v) = %v, want %v", tc.e, err, tc.want)
		}
	}
	var rl *cloud.RateLimitError
	if err := wrap(&apiError{Status: 429, RetryAfter: 5 * time.Second}); !errors.As(err, &rl) || rl.RetryAfter != 5*time.Second {
		t.Errorf("wrap 429 with Retry-After = %v", err)
	}
	if err := wrap(&apiError{Status: 400, Message: "Invalid plan"}); errors.Is(err, cloud.ErrQuota) || errors.Is(err, cloud.ErrSoldOut) {
		t.Errorf("wrap(invalid plan) = %v", err)
	}
}
