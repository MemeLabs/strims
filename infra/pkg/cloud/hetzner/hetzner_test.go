// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package hetzner

import (
	"context"
	"errors"
	"maps"
	"math"
	"net/netip"
	"os"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
	"github.com/hetznercloud/hcloud-go/v2/hcloud"
)

var lifecycleSpec = cloudtest.LifecycleSpec("nbg1", "cx23")

// now is late in the month the nodes cassette's servers were made in.
var now = time.Date(2026, 11, 29, 12, 30, 0, 0, time.UTC)

func replay(t *testing.T, cassette string) (*Provider, *cloudtest.Player) {
	pl := cloudtest.Replay(t, cassette)
	p := New("hetzner", nil, hcloud.WithToken("test"), hcloud.WithHTTPClient(pl.Client()))
	p.now = func() time.Time { return now }
	return p, pl
}

func TestMarket(t *testing.T) {
	p, _ := replay(t, "testdata/market.json")
	cloudtest.Market(t, p)

	c, err := p.Catalog(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	var found int
	for _, l := range c.Locations {
		if l.ID == "fsn1" {
			found++
			if l.Country != "DE" || l.City != "Falkenstein" || l.Zone != "eu-central" || math.Abs(l.Lat-50.48) > 0.01 {
				t.Errorf("fsn1 = %+v", l)
			}
		}
	}
	for _, pl := range c.Plans {
		if pl.ID == "cx23" {
			found++
			if pl != (cloud.Plan{ID: "cx23", Kind: cloud.KindCloud, CPUs: 2, Arch: "amd64", MemoryMiB: 4096, DiskGB: 40}) {
				t.Errorf("cx23 = %+v", pl)
			}
		}
	}
	for _, o := range c.Offers {
		if o.Plan != "cx23" || o.Location != "nbg1" {
			continue
		}
		found++
		usd := func(a float64) cloud.Money { return cloud.Money{Amount: a, Currency: "USD"} }
		tm := o.Terms[0]
		if len(o.Terms) != 1 || tm.Name != "hourly" || tm.Rate != usd(0.0104) || *tm.Cap != usd(6.49) || tm.Increment != time.Hour {
			t.Errorf("cx23 at nbg1 terms = %+v", o.Terms)
		}
		if o.Traffic.Included != 20<<40 || !o.Traffic.Metered || o.Traffic.Pool != cloud.PoolNode || !o.Traffic.Prorated || math.Abs(o.Traffic.OveragePerGB.Amount-1.2e9/(1<<40)) > 1e-12 {
			t.Errorf("cx23 at nbg1 traffic = %+v", o.Traffic)
		}
		if o.IPv4 == nil || *o.IPv4 != usd(0.6) {
			t.Errorf("cx23 at nbg1 IPv4 = %v", o.IPv4)
		}
	}
	for _, o := range c.Offers {
		if !o.UnavailableAfter.IsZero() && !o.UnavailableAfter.After(now) {
			t.Errorf("offer of %s at %s retired %s", o.Plan, o.Location, o.UnavailableAfter)
		}
	}
	if found != 3 {
		t.Errorf("found %d of fsn1, cx23 and cx23 at nbg1", found)
	}

	a, err := p.Availability(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	orderable := map[cloud.PlanAt]bool{}
	for _, at := range a.Orderable {
		orderable[at] = true
	}
	if !orderable[cloud.PlanAt{Plan: "cx23", Location: "nbg1"}] || orderable[cloud.PlanAt{Plan: "cx23", Location: "fsn1"}] {
		t.Errorf("orderable cx23: nbg1 %v, fsn1 %v; want nbg1 only", orderable[cloud.PlanAt{Plan: "cx23", Location: "nbg1"}], orderable[cloud.PlanAt{Plan: "cx23", Location: "fsn1"}])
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
	if core.ID != "1" || core.Name != "core" || core.Managed || len(core.Labels) != 0 || core.State != cloud.StateRunning ||
		core.Location != "nbg1" || core.Plan != "cx23" || core.Provider != "hetzner" || !core.CreatedAt.Equal(created) || core.Term != "hourly" {
		t.Errorf("core = %+v", core)
	}
	if core.IPv4[0] != netip.MustParseAddr("203.0.113.1") || core.IPv6[0] != netip.MustParseAddr("2001:db8:0:1::1") {
		t.Errorf("core addresses = %v %v", core.IPv4, core.IPv6)
	}
	if !relay.Managed || !maps.Equal(relay.Labels, map[string]string{"role": "relay"}) {
		t.Errorf("relay = %+v", relay)
	}
	// 650 hours this month at 0.0104 pass the 6.49 cap.
	if want := time.Date(2026, 12, 1, 0, 0, 0, 0, time.UTC); !core.PaidThrough.Equal(want) {
		t.Errorf("PaidThrough = %s, want %s", core.PaidThrough, want)
	}

	if err := p.Delete(ctx, "1"); !errors.Is(err, cloud.ErrUnmanaged) {
		t.Errorf("Delete unmanaged = %v", err)
	}
	if _, err := p.SetLabels(ctx, "1", nil); !errors.Is(err, cloud.ErrUnmanaged) {
		t.Errorf("SetLabels unmanaged = %v", err)
	}
	if _, err := p.Get(ctx, "3"); !errors.Is(err, cloud.ErrNotFound) {
		t.Errorf("Get missing = %v", err)
	}
	for _, r := range pl.Requests {
		if r.Method != "GET" {
			t.Errorf("sent %s %s", r.Method, r.URL)
		}
	}

	u, err := p.Usage(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(u.Pools) != 2 || u.Pools[1] != (cloud.TrafficPool{Scope: cloud.PoolNode, Node: "2", Included: 20 << 40, Used: 25 << 40, OveragePerGB: cloud.Money{Amount: 1.2e9 / (1 << 40), Currency: "USD"}}) {
		t.Errorf("pools = %+v", u.Pools)
	}
	if u.Nodes[1] != (cloud.NodeUsage{Node: "2", EgressBytes: 25 << 40, IngressBytes: 1000}) {
		t.Errorf("node usage = %+v", u.Nodes)
	}
	// Two capped servers and 5 TiB over at 1.2 a TiB.
	if u.Accrued == nil || math.Abs(u.Accrued.Amount-(2*6.49+5*1.2)) > 1e-9 || u.Accrued.Currency != "USD" {
		t.Errorf("accrued = %+v", u.Accrued)
	}
	if !u.PeriodStart.Equal(time.Date(2026, 11, 1, 0, 0, 0, 0, time.UTC)) || !u.PeriodEnd.Equal(time.Date(2026, 12, 1, 0, 0, 0, 0, time.UTC)) {
		t.Errorf("period %s..%s", u.PeriodStart, u.PeriodEnd)
	}
}

func TestPaidThrough(t *testing.T) {
	st := &hcloud.ServerType{Pricings: []hcloud.ServerTypeLocationPricing{{
		Location: &hcloud.Location{Name: "nbg1"},
		Hourly:   hcloud.Price{Gross: "1"},
		Monthly:  hcloud.Price{Gross: "100"},
	}}}
	s := &hcloud.Server{Created: time.Date(2026, 11, 2, 10, 20, 0, 0, time.UTC), ServerType: st, Location: &hcloud.Location{Name: "nbg1"}}
	for _, tc := range []struct{ now, want time.Time }{
		{time.Date(2026, 11, 2, 10, 20, 0, 0, time.UTC), time.Date(2026, 11, 2, 11, 20, 0, 0, time.UTC)},
		{time.Date(2026, 11, 2, 12, 5, 0, 0, time.UTC), time.Date(2026, 11, 2, 12, 20, 0, 0, time.UTC)},
		{time.Date(2026, 11, 6, 13, 0, 0, 0, time.UTC), time.Date(2026, 11, 6, 13, 20, 0, 0, time.UTC)},
		{time.Date(2026, 11, 6, 14, 0, 0, 0, time.UTC), time.Date(2026, 12, 1, 0, 0, 0, 0, time.UTC)},
	} {
		if got := paidThrough(s, tc.now); !got.Equal(tc.want) {
			t.Errorf("paidThrough at %s = %s, want %s", tc.now, got, tc.want)
		}
	}
}

func TestWrap(t *testing.T) {
	for code, want := range map[hcloud.ErrorCode]error{
		hcloud.ErrorCodeNotFound:              cloud.ErrNotFound,
		hcloud.ErrorCodeUniquenessError:       cloud.ErrExists,
		hcloud.ErrorCodeResourceLimitExceeded: cloud.ErrQuota,
		hcloud.ErrorCodeResourceUnavailable:   cloud.ErrSoldOut,
		hcloud.ErrorCodeRateLimitExceeded:     cloud.ErrRateLimited,
	} {
		if err := wrap(hcloud.Error{Code: code}); !errors.Is(err, want) {
			t.Errorf("wrap(%s) = %v, want %v", code, err, want)
		}
	}
}
