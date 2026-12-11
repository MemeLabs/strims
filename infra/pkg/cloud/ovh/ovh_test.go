// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package ovh

import (
	"context"
	"errors"
	"math"
	"net/netip"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
)

var lifecycleSpec = cloudtest.LifecycleSpec("US-EAST-VA-1", "d2-2")

// replayProject and replayConfig's credentials stand in for the recorded
// accounts' real ones.
const replayProject = "cloudtestproject"

var replayConfig = Config{ClientID: "client-id", ClientSecret: "client-secret"}

// now is the day the market cassettes were recorded.
var now = time.Date(2026, 12, 11, 12, 0, 0, 0, time.UTC)

func replay(t *testing.T, cassette, endpoint, project string) (*Provider, *cloudtest.Player) {
	pl := cloudtest.Replay(t, cassette)
	c := replayConfig
	c.Endpoint, c.ProjectID = endpoint, project
	p, err := New("ovh", c, pl.Client())
	if err != nil {
		t.Fatal(err)
	}
	p.now = func() time.Time { return now }
	return p, pl
}

func usd(a float64) cloud.Money { return cloud.Money{Amount: a, Currency: "USD"} }

func near(a, b cloud.Money) bool {
	return a.Currency == b.Currency && math.Abs(a.Amount-b.Amount) < 1e-9
}

func TestMarketUS(t *testing.T) {
	p, _ := replay(t, "testdata/market_us.json", "ovh-us", "")
	cloudtest.Market(t, p)
	ctx := context.Background()

	c, err := p.Catalog(ctx)
	if err != nil {
		t.Fatal(err)
	}
	locations := map[string]cloud.Location{}
	for _, l := range c.Locations {
		locations[l.ID] = l
	}
	if l := locations["US-EAST-VA-1"]; l != (cloud.Location{ID: "US-EAST-VA-1", Country: "US", City: "Vint Hill", Lat: 38.75, Lng: -77.67, Zone: zone}) {
		t.Errorf("US-EAST-VA-1 = %+v", l)
	}
	if l := locations["US-WEST-OR-1"]; l.Lng > -120 || l.Country != "US" {
		t.Errorf("US-WEST-OR-1 = %+v", l)
	}
	for _, pl := range c.Plans {
		if pl.ID == "d2-2" && pl != (cloud.Plan{ID: "d2-2", Kind: cloud.KindCloud, CPUs: 1, Arch: "amd64", MemoryMiB: 2048, DiskGB: 25, NICMbps: 100}) {
			t.Errorf("d2-2 = %+v", pl)
		}
	}
	var found bool
	for _, o := range c.Offers {
		if o.Plan != "d2-2" || o.Location != "US-EAST-VA-1" {
			continue
		}
		found = true
		if len(o.Terms) != 2 ||
			o.Terms[0].Name != hourly || !near(o.Terms[0].Rate, usd(0.0129)) || o.Terms[0].Increment != time.Hour || o.Terms[0].Cap != nil ||
			o.Terms[1].Name != monthly || !near(o.Terms[1].Rate, usd(7.08)) || o.Terms[1].Increment != cloud.Month || o.Terms[1].Commitment != cloud.Month {
			t.Errorf("d2-2 terms = %+v", o.Terms)
		}
		if o.Traffic.Metered || o.IPv4 != nil {
			t.Errorf("d2-2 traffic %+v, IPv4 %v", o.Traffic, o.IPv4)
		}
	}
	if !found {
		t.Error("no d2-2 offer at US-EAST-VA-1")
	}

	a, err := p.Availability(ctx)
	if err != nil {
		t.Fatal(err)
	}
	want := map[cloud.Resource]int64{cloud.ResourceInstances: 10, cloud.ResourceCPUs: 34, cloud.ResourceMemoryMiB: 430080}
	for _, q := range a.Quotas {
		if q.Location == "US-EAST-VA-1" && q.Limit != want[q.Resource] {
			t.Errorf("US-EAST-VA-1 %s limit %d, want %d", q.Resource, q.Limit, want[q.Resource])
		}
	}

	u, err := p.Usage(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if u.Accrued == nil || !near(*u.Accrued, usd(0.087903)) || !u.PeriodStart.Equal(time.Date(2026, 12, 1, 0, 0, 0, 0, time.UTC)) {
		t.Errorf("usage = %+v", u)
	}
}

func TestMarketCA(t *testing.T) {
	p, _ := replay(t, "testdata/market_ca.json", "ovh-ca", "")
	cloudtest.Market(t, p)

	c, err := p.Catalog(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	for _, l := range c.Locations {
		if l.ID == "UK1" && l.Country != "GB" {
			t.Errorf("UK1 = %+v", l)
		}
	}
	offers := map[cloud.PlanAt]cloud.Offer{}
	for _, o := range c.Offers {
		offers[cloud.PlanAt{Plan: o.Plan, Location: o.Location}] = o
	}
	gra := offers[cloud.PlanAt{Plan: "d2-2", Location: "GRA11"}]
	if len(gra.Terms) != 2 || !near(gra.Terms[0].Rate, usd(0.0123)) || !near(gra.Terms[1].Rate, usd(6.74)) {
		t.Errorf("d2-2 at GRA11 terms = %+v", gra.Terms)
	}
	if gra.IPv4 == nil || !near(*gra.IPv4, usd(0.00319*730)) {
		t.Errorf("d2-2 at GRA11 IPv4 = %v", gra.IPv4)
	}
	// 3-AZ regions price flavors with their own plan codes.
	if par := offers[cloud.PlanAt{Plan: "b3-8", Location: "EU-WEST-PAR"}]; len(par.Terms) != 1 || !near(par.Terms[0].Rate, usd(0.0605)) {
		t.Errorf("b3-8 at EU-WEST-PAR terms = %+v", par.Terms)
	}
}

func TestLifecycle(t *testing.T) {
	if _, err := os.Stat("testdata/lifecycle.json"); err != nil {
		t.Skip("no lifecycle cassette: record one with go test -tags live -run TestLiveLifecycle")
	}
	p, _ := replay(t, "testdata/lifecycle.json", "ovh-us", "")
	cloudtest.Lifecycle(t, p, lifecycleSpec, cloud.Poller{})
}

func TestNodes(t *testing.T) {
	ctx := context.Background()
	p, pl := replay(t, "testdata/nodes.json", "ovh-us", replayProject)
	ns, err := p.List(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(ns) != 2 {
		t.Fatalf("List = %d nodes", len(ns))
	}
	vin, relay := ns[0], ns[1]
	created := time.Date(2026, 12, 2, 10, 20, 0, 0, time.UTC)
	if vin.ID != "1" || vin.Name != "ovh-vin-1" || vin.Managed || len(vin.Labels) != 0 || vin.State != cloud.StateRunning ||
		vin.Location != "US-EAST-VA-1" || vin.Plan != "b3-8" || vin.Provider != "ovh" || !vin.CreatedAt.Equal(created) || vin.Term != hourly {
		t.Errorf("ovh-vin-1 = %+v", vin)
	}
	if len(vin.IPv4) != 1 || vin.IPv4[0] != netip.MustParseAddr("203.0.113.1") || len(vin.IPv6) != 1 || vin.IPv6[0] != netip.MustParseAddr("2001:db8:0:1::1") {
		t.Errorf("ovh-vin-1 addresses = %v %v", vin.IPv4, vin.IPv6)
	}
	if want := time.Date(2026, 12, 11, 12, 20, 0, 0, time.UTC); !vin.PaidThrough.Equal(want) {
		t.Errorf("ovh-vin-1 PaidThrough = %s, want %s", vin.PaidThrough, want)
	}
	if relay.Name != "relay-1" || !relay.Managed || relay.Plan != "d2-2" || relay.State != cloud.StateStopped || relay.Term != monthly {
		t.Errorf("relay-1 = %+v", relay)
	}
	if want := time.Date(2027, 1, 1, 0, 0, 0, 0, time.UTC); !relay.PaidThrough.Equal(want) {
		t.Errorf("relay-1 PaidThrough = %s, want %s", relay.PaidThrough, want)
	}

	if err := p.Delete(ctx, "1"); !errors.Is(err, cloud.ErrUnmanaged) {
		t.Errorf("Delete unmanaged = %v", err)
	}
	if _, err := p.SetLabels(ctx, "2", map[string]string{"role": "relay"}); !errors.Is(err, cloud.ErrUnsupported) {
		t.Errorf("SetLabels = %v", err)
	}
	spec := cloud.NodeSpec{Name: "relay-1", Location: "US-WEST-OR-1", Plan: "d2-2"}
	if n, err := p.Create(ctx, spec); !errors.Is(err, cloud.ErrExists) || n == nil || n.ID != "2" {
		t.Errorf("Create existing = %v, %v", n, err)
	}
	spec.SSHKeys = []string{cloudtest.SSHKey, cloudtest.SSHKey}
	if _, err := p.Create(ctx, spec); !errors.Is(err, cloud.ErrUnsupported) {
		t.Errorf("Create with two keys = %v", err)
	}
	if _, err := p.Get(ctx, "3"); !errors.Is(err, cloud.ErrNotFound) {
		t.Errorf("Get missing = %v", err)
	}

	u, err := p.Usage(ctx)
	if err != nil {
		t.Fatal(err)
	}
	perGB := usd(0.0109 * 1e9 / (1 << 30))
	if len(u.Pools) != 1 || u.Pools[0].Scope != cloud.PoolLocation || u.Pools[0].Location != "SGP1" ||
		u.Pools[0].Included != 1024<<30 || u.Pools[0].Used != 1536<<30 || !near(u.Pools[0].OveragePerGB, perGB) {
		t.Errorf("pools = %+v", u.Pools)
	}
	if len(u.Nodes) != 2 || u.Nodes[1] != (cloud.NodeUsage{Node: "2", EgressBytes: 2e9}) {
		t.Errorf("node usage = %+v", u.Nodes)
	}
	if u.Accrued == nil || !near(*u.Accrued, usd(20)) || !u.PeriodEnd.Equal(time.Date(2027, 1, 1, 0, 0, 0, 0, time.UTC)) {
		t.Errorf("usage = %+v", u)
	}

	for _, r := range pl.Requests {
		if r.Method != "GET" && !strings.HasSuffix(r.URL, "/oauth2/token") {
			t.Errorf("sent %s %s", r.Method, r.URL)
		}
	}
}

func TestMeteredOffer(t *testing.T) {
	pr := &prices{currency: "USD", byCode: map[string][]pricing{
		"d2-2.consumption": {{Price: 1230000}},
		"bandwidth_instance_out.consumption.SGP1": {
			{Price: 0, Quantity: quantity{Min: 1, Max: new(int64(1024))}},
			{Price: 1090000, Quantity: quantity{Min: 1025}},
		},
	}}
	code := "d2-2.consumption"
	f := flavor{Name: "d2-2", Region: "SGP1"}
	f.PlanCodes.Hourly = &code
	o, ok := pr.offer(f)
	if !ok || !o.Traffic.Metered || o.Traffic.Pool != cloud.PoolLocation || o.Traffic.Included != 0 || !near(o.Traffic.OveragePerGB, usd(0.0109*1e9/(1<<30))) {
		t.Errorf("SGP1 offer = %+v", o)
	}
	f.Region = "GRA11"
	if o, _ := pr.offer(f); o.Traffic.Metered {
		t.Errorf("GRA11 traffic = %+v", o.Traffic)
	}
}

func TestPaidThrough(t *testing.T) {
	created := time.Date(2026, 11, 2, 10, 20, 0, 0, time.UTC)
	for _, tc := range []struct {
		term      string
		now, want time.Time
	}{
		{hourly, created, time.Date(2026, 11, 2, 11, 20, 0, 0, time.UTC)},
		{hourly, time.Date(2026, 11, 2, 12, 5, 0, 0, time.UTC), time.Date(2026, 11, 2, 12, 20, 0, 0, time.UTC)},
		{hourly, time.Date(2026, 11, 30, 23, 30, 0, 0, time.UTC), time.Date(2026, 12, 1, 0, 20, 0, 0, time.UTC)},
		{monthly, created, time.Date(2026, 12, 1, 0, 0, 0, 0, time.UTC)},
		{monthly, time.Date(2026, 12, 31, 23, 0, 0, 0, time.UTC), time.Date(2027, 1, 1, 0, 0, 0, 0, time.UTC)},
	} {
		if got := paidThrough(created, tc.term, tc.now); !got.Equal(tc.want) {
			t.Errorf("paidThrough %s at %s = %s, want %s", tc.term, tc.now, got, tc.want)
		}
	}
}

func TestState(t *testing.T) {
	for s, want := range map[string]cloud.State{
		"BUILD":    cloud.StateProvisioning,
		"REBUILD":  cloud.StateProvisioning,
		"ACTIVE":   cloud.StateRunning,
		"SHUTOFF":  cloud.StateStopped,
		"SHELVED":  cloud.StateStopped,
		"DELETING": cloud.StateDeleting,
		"ERROR":    cloud.StateFailed,
		"RESCUE":   cloud.StateUnknown,
	} {
		if got := state(s); got != want {
			t.Errorf("state(%s) = %v, want %v", s, got, want)
		}
	}
}

func TestWrap(t *testing.T) {
	for _, tc := range []struct {
		err  *apiError
		want error
	}{
		{&apiError{Status: 404, Class: "Client::NotFound"}, cloud.ErrNotFound},
		{&apiError{Status: 409, Class: "Client::Conflict"}, cloud.ErrExists},
		{&apiError{Status: 429, Class: "Client::TooManyRequests"}, cloud.ErrRateLimited},
		{&apiError{Status: 400, Message: "Quota exceeded for cores"}, cloud.ErrQuota},
		{&apiError{Status: 400, Message: "Flavor d2-2 is not available in region GRA11"}, cloud.ErrSoldOut},
	} {
		if err := wrap(tc.err); !errors.Is(err, tc.want) {
			t.Errorf("wrap(%v) = %v, want %v", tc.err, err, tc.want)
		}
	}
	var rl *cloud.RateLimitError
	if err := wrap(&apiError{Status: 429, RetryAfter: 5 * time.Second}); !errors.As(err, &rl) || rl.RetryAfter != 5*time.Second {
		t.Errorf("wrap(429) = %v", err)
	}
}
