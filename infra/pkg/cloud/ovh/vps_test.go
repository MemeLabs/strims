// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package ovh

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"net/netip"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
)

var vpsSpec = cloudtest.LifecycleSpec("US-EAST-VA", "vps-2027-model1")

func TestVPSMarket(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	v := f.provider()
	cloudtest.Market(t, v)

	c, err := v.Catalog(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(c.Plans) != 1 || c.Plans[0] != (cloud.Plan{ID: "vps-2027-model1", Kind: cloud.KindCloud, CPUs: 2, Arch: "amd64", MemoryMiB: 4096, DiskGB: 40, NICMbps: 500}) {
		t.Errorf("plans = %+v", c.Plans)
	}
	if len(c.Locations) != 2 || c.Locations[0].ID != "US-EAST-VA" || c.Locations[0].Country != "US" || c.Locations[1].ID != "US-WEST-OR" {
		t.Errorf("locations = %+v", c.Locations)
	}
	if len(c.Offers) != 2 {
		t.Fatalf("offers = %+v", c.Offers)
	}
	want := []cloud.Term{
		{Name: monthly, Rate: usd(5.35), Increment: cloud.Month, Commitment: cloud.Month, Setup: usd(0), Notice: vpsNotice},
		// The backup option's promotion ends, so it is paid for.
		{Name: upfront6, Rate: usd(5.08 * 6), Increment: 6 * cloud.Month, Commitment: 6 * cloud.Month, Setup: usd(0), Notice: vpsNotice},
		{Name: upfront12, Rate: usd((4.54 + 0.5) * 12), Increment: 12 * cloud.Month, Commitment: 12 * cloud.Month, Setup: usd(0), Notice: vpsNotice},
	}
	got := c.Offers[0].Terms
	if len(got) != len(want) {
		t.Fatalf("terms = %+v", got)
	}
	for i := range want {
		g, w := got[i], want[i]
		if g.Name != w.Name || !near(g.Rate, w.Rate) || g.Increment != w.Increment || g.Commitment != w.Commitment || g.Notice != w.Notice || g.Setup.Amount != 0 {
			t.Errorf("term %d = %+v, want %+v", i, g, w)
		}
	}
	if o := c.Offers[0].Traffic; o != (cloud.Traffic{}) {
		t.Errorf("traffic = %+v", o)
	}

	a, err := v.Availability(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if want := []cloud.PlanAt{{Plan: "vps-2027-model1", Location: "US-EAST-VA"}}; !slices.Equal(a.Orderable, want) {
		t.Errorf("orderable = %+v, want %+v", a.Orderable, want)
	}
}

// vpsRecorded is when the VPS market cassettes were recorded.
var vpsRecorded = time.Date(2026, 12, 14, 23, 50, 0, 0, time.UTC)

func replayVPS(t *testing.T, endpoint, cassette string) (*VPS, *cloudtest.Player) {
	pl := cloudtest.Replay(t, cassette)
	v, err := NewVPS("vps", VPSConfig{Endpoint: endpoint, ClientID: replayConfig.ClientID, ClientSecret: replayConfig.ClientSecret}, pl.Client())
	if err != nil {
		t.Fatal(err)
	}
	v.now = func() time.Time { return vpsRecorded }
	return v, pl
}

func TestVPSMarketUS(t *testing.T) {
	ctx := context.Background()
	v, pl := replayVPS(t, "ovh-us", "testdata/vps_market_us.json")
	c, err := v.Catalog(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(c.Plans) != 30 || len(c.Locations) != 10 || len(c.Offers) != 100 {
		t.Errorf("%d plans, %d locations, %d offers", len(c.Plans), len(c.Locations), len(c.Offers))
	}
	for _, l := range c.Locations {
		if l.ID == "SGP" || l.ID == "SYD" || l.ID == "YNM" {
			t.Errorf("location %s sold", l.ID)
		}
	}
	i := slices.IndexFunc(c.Offers, func(o cloud.Offer) bool { return o.Plan == "vps-2027-model2" && o.Location == "US-EAST-VA" })
	if i < 0 {
		t.Fatal("no vps-2027-model2 at US-EAST-VA")
	}
	var rates []float64
	for _, tm := range c.Offers[i].Terms {
		rates = append(rates, tm.Rate.Amount)
	}
	if want := []float64{10, 57, 102}; len(rates) != 3 || !near(usd(rates[0]), usd(want[0])) || !near(usd(rates[1]), usd(want[1])) || !near(usd(rates[2]), usd(want[2])) {
		t.Errorf("vps-2027-model2 rates = %v, want %v", rates, want)
	}
	p := c.Plans[slices.IndexFunc(c.Plans, func(p cloud.Plan) bool { return p.ID == "vps-2027-model2" })]
	if p.CPUs != 4 || p.MemoryMiB != 8192 || p.DiskGB != 75 || p.NICMbps != 1000 {
		t.Errorf("vps-2027-model2 = %+v", p)
	}
	if o := v.market.options["vps-2027-model2"][monthly]; len(o) != 3 {
		t.Errorf("vps-2027-model2's options = %v", o)
	}

	a, err := v.Availability(ctx)
	if err != nil {
		t.Fatal(err)
	}
	want := []cloud.PlanAt{{Plan: "vps-2027-model1", Location: "US-EAST-VA"}, {Plan: "vps-2027-model2", Location: "US-EAST-VA"}}
	if !slices.Equal(a.Orderable, want) {
		t.Errorf("orderable = %v, want %v", a.Orderable, want)
	}
	for _, r := range pl.Requests {
		if r.Method != "GET" {
			t.Errorf("sent %s %s", r.Method, r.URL)
		}
	}
}

// TestVPSMarketCA: WE's Linux stock was all in APAC, which isn't sold.
func TestVPSMarketCA(t *testing.T) {
	ctx := context.Background()
	v, _ := replayVPS(t, "ovh-ca", "testdata/vps_market_ca.json")
	c, err := v.Catalog(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(c.Plans) != 10 || len(c.Locations) != 8 || c.Offers[0].Terms[0].Rate.Currency != "USD" {
		t.Errorf("%d plans, %d locations, offer %+v", len(c.Plans), len(c.Locations), c.Offers[0])
	}
	a, err := v.Availability(ctx)
	if err != nil || len(a.Orderable) != 0 {
		t.Errorf("Availability = %+v, %v", a, err)
	}
}

// running drives n's order until it runs.
func running(t *testing.T, v *VPS, id string) *cloud.Node {
	t.Helper()
	for range 20 {
		n, err := v.Get(context.Background(), id)
		if err != nil {
			t.Fatal(err)
		}
		if n.State == cloud.StateRunning {
			return n
		}
	}
	t.Fatalf("%s never runs", id)
	return nil
}

func TestVPSLifecycle(t *testing.T) {
	f := newFakeVPSAPI(t)
	cloudtest.Lifecycle(t, f.provider(), vpsSpec, cloud.Poller{})

	if len(f.orders) != 1 {
		t.Fatalf("orders = %+v", f.orders)
	}
	var c *fakeCart
	for _, fc := range f.carts {
		if fc.ReadOnly {
			c = fc
		}
	}
	if c == nil || c.Plan != vpsSpec.Plan || c.Config["vps_datacenter"] != "US-EAST-VA" || c.Config["vps_os"] != "Ubuntu 24.04" ||
		!slices.Equal(c.Options, []string{"option-linux", "option-backup-1", "option-storage-local"}) {
		t.Errorf("order cart = %+v", c)
	}
	var sn string
	for _, o := range f.orders {
		sn = o.VPS
	}
	rb := f.Rebuilds[sn]
	if len(rb) != 1 || rb[0]["imageId"] != "img-ubuntu" || rb[0]["publicSshKey"] != cloudtest.SSHKey || rb[0]["doNotSendPassword"] != true ||
		!strings.Contains(rb[0]["postInstallScript"].(string), "cloud-init clean") {
		t.Errorf("rebuilds = %+v", rb)
	}
	if d := f.vpses[sn].DisplayName; d != "managed-cloudtest-lifecycle" {
		t.Errorf("displayName = %q", d)
	}
	r := f.Renews[sn]
	if len(r) != 1 || !r[0].DeleteAtExpiration || !r[0].Automatic || r[0].Period == nil || *r[0].Period != 1 {
		t.Errorf("renews = %+v", r)
	}
}

func TestVPSNode(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	v := f.provider()
	if _, err := v.Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	n := running(t, v, vpsSpec.Name)
	if n.ID != vpsSpec.Name || n.Name != vpsSpec.Name || !n.Managed || n.Location != "US-EAST-VA" || n.Plan != "vps-2027-model1" || n.Term != monthly ||
		!n.CreatedAt.Equal(now) || !n.PaidThrough.Equal(time.Date(2027, 1, 11, 0, 0, 0, 0, time.UTC)) {
		t.Errorf("node = %+v", n)
	}
	if !slices.Equal(n.IPv4, []netip.Addr{netip.MustParseAddr("203.0.113.9")}) || !slices.Equal(n.IPv6, []netip.Addr{netip.MustParseAddr("2001:db8::9")}) {
		t.Errorf("addresses = %v %v", n.IPv4, n.IPv6)
	}

	// A fresh driver finds it by its displayName and record.
	if n, err := f.provider().Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateRunning || n.Plan != "vps-2027-model1" || n.Unbooted || !n.CreatedAt.Equal(now) {
		t.Errorf("Get after restart = %+v, %v", n, err)
	}

	// Past half its life, its record is extended.
	later := f.provider()
	later.now = func() time.Time { return now.Add(20 * 24 * time.Hour) }
	if _, err := later.List(ctx); err != nil {
		t.Fatal(err)
	}
	for _, c := range f.carts {
		if r, ok := parseRecord(c.Description); ok && r.order != 0 && !c.Expire.Equal(now.Add(20*24*time.Hour+cartTTL)) {
			t.Errorf("record expires %s", c.Expire)
		}
	}

	// Gone within its term, it can only be a delivery not shown yet; gone
	// at its expiry, it leaves no records.
	if err := v.Delete(ctx, vpsSpec.Name); err != nil {
		t.Fatal(err)
	}
	for _, o := range f.orders {
		delete(f.vpses, o.VPS)
	}
	if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateProvisioning || len(f.carts) == 0 {
		t.Errorf("Get gone within its term = %+v, %v", n, err)
	}
	v.now = func() time.Time { return now.AddDate(0, 1, -1).Add(time.Hour) }
	if _, err := v.Get(ctx, vpsSpec.Name); !errors.Is(err, cloud.ErrNotFound) {
		t.Errorf("Get after expiry = %v", err)
	}
	if len(f.carts) != 0 {
		t.Errorf("carts left = %+v", f.carts)
	}
}

func TestVPSUnbooted(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	if _, err := f.provider().Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	for _, o := range f.orders {
		f.deliver(o)
	}

	// The driver that ordered it is gone, and its spec with it.
	v := f.provider()
	n, err := v.Get(ctx, vpsSpec.Name)
	if err != nil || n.State != cloud.StateProvisioning || !n.Unbooted || !n.Managed {
		t.Fatalf("Get = %+v, %v; want it unbooted", n, err)
	}
	if len(f.Rebuilds) != 0 {
		t.Fatalf("rebuilt without a spec: %+v", f.Rebuilds)
	}
	n, err = v.Create(ctx, vpsSpec)
	if !errors.Is(err, cloud.ErrExists) || n == nil || n.ID != vpsSpec.Name || n.Unbooted || !n.CreatedAt.Equal(now) {
		t.Fatalf("Create unbooted = %+v, %v", n, err)
	}
	if len(f.Rebuilds) != 1 {
		t.Errorf("rebuilds = %+v", f.Rebuilds)
	}
	running(t, v, vpsSpec.Name)
}

func TestVPSRestartBeforeDelivery(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	if _, err := f.provider().Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	v := f.provider()
	if n, err := v.Create(ctx, vpsSpec); !errors.Is(err, cloud.ErrExists) || n.State != cloud.StateProvisioning || n.Unbooted {
		t.Fatalf("Create ordered = %+v, %v", n, err)
	}
	running(t, v, vpsSpec.Name)
	if len(f.Rebuilds) != 1 || len(f.orders) != 1 {
		t.Errorf("rebuilds = %+v, orders = %+v", f.Rebuilds, f.orders)
	}
}

func TestVPSLostRecord(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	// Orders of another plan or datacenter since the cart, and one of the
	// same before it, aren't this one's.
	f.orders[2] = &fakeOrder{ID: 2, Date: now.Add(-time.Hour), Status: "delivered", Plan: "vps-2027-model1", DC: "US-EAST-VA"}
	f.orders[50] = &fakeOrder{ID: 50, Date: now, Status: "delivered", Plan: "vps-2027-model2", DC: "US-EAST-VA"}
	f.orders[60] = &fakeOrder{ID: 60, Date: now, Status: "delivered", Plan: "vps-2027-model1", DC: "US-WEST-OR"}
	f.failRecords = 1
	v := f.provider()
	if _, err := v.Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	var order int64
	for id := range f.orders {
		order = max(order, id)
	}
	recorded := func() bool {
		return slices.ContainsFunc(slices.Collect(maps.Values(f.carts)), func(c *fakeCart) bool {
			r, ok := parseRecord(c.Description)
			return ok && r.order == order
		})
	}
	if f.failRecords != 0 || recorded() {
		t.Fatal("Create recorded its order")
	}
	n, err := f.provider().Get(ctx, vpsSpec.Name)
	if err != nil || n.State != cloud.StateProvisioning {
		t.Fatalf("Get = %+v, %v", n, err)
	}
	if !recorded() {
		t.Errorf("no record of order %d in %+v", order, f.carts)
	}
	running(t, v, vpsSpec.Name)
}

func TestVPSAbandonedCart(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	r := record{name: vpsSpec.Name, plan: vpsSpec.Plan, location: vpsSpec.Location, term: monthly}
	f.carts["cart-1"] = &fakeCart{ID: "cart-1", Description: r.description(), Expire: now.Add(cartTTL), Assigned: true, Config: map[string]string{}}
	// A delete's record its order's carts left.
	f.carts["cart-2"] = &fakeCart{ID: "cart-2", Description: cancelPrefix + vpsSpec.Name, Expire: now.Add(cartTTL), Assigned: true, Config: map[string]string{}}
	v := f.provider()
	if ns, err := v.List(ctx); err != nil || len(ns) != 0 {
		t.Fatalf("List = %+v, %v", ns, err)
	}
	if _, err := v.Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	if f.carts["cart-1"] != nil || f.carts["cart-2"] != nil {
		t.Error("abandoned carts kept")
	}
	running(t, v, vpsSpec.Name)
}

func TestVPSCancelledOrder(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	f.cancel = true
	v := f.provider()
	if _, err := v.Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateProvisioning {
		t.Fatalf("Get = %+v, %v", n, err)
	}
	n, err := v.Get(ctx, vpsSpec.Name)
	if err != nil || n.State != cloud.StateFailed {
		t.Fatalf("Get = %+v, %v; want it failed", n, err)
	}
	if err := v.Delete(ctx, vpsSpec.Name); err != nil {
		t.Fatal(err)
	}
	if _, err := v.Get(ctx, vpsSpec.Name); !errors.Is(err, cloud.ErrNotFound) || len(f.carts) != 0 {
		t.Errorf("Get after Delete = %v, carts %+v", err, f.carts)
	}

	// Deleted before OVH cancels it, it goes as it's cancelled.
	f = newFakeVPSAPI(t)
	f.cancel = true
	v = f.provider()
	if _, err := v.Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	if err := v.Delete(ctx, vpsSpec.Name); err != nil {
		t.Fatal(err)
	}
	if _, err := v.Get(ctx, vpsSpec.Name); !errors.Is(err, cloud.ErrNotFound) || len(f.carts) != 0 {
		t.Errorf("Get after the cancellation = %v, carts %+v", err, f.carts)
	}
	// Its name bought again is a node of its own.
	f.cancel = false
	if _, err := v.Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	running(t, v, vpsSpec.Name)
}

// lastOrder is f's newest order.
func lastOrder(f *fakeVPSAPI) *fakeOrder {
	var o *fakeOrder
	for _, x := range f.orders {
		if o == nil || x.ID > o.ID {
			o = x
		}
	}
	return o
}

// TestVPSDeliveryLag: an order delivered before its VPS shows is in flight
// still, and buying its name again buys nothing.
func TestVPSDeliveryLag(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	f.lag = true
	if _, err := f.provider().Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	v := f.provider()
	for range 3 {
		if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateProvisioning || n.Unbooted {
			t.Fatalf("Get = %+v, %v", n, err)
		}
	}
	o := lastOrder(f)
	if o.Status != "delivered" || len(f.carts) == 0 {
		t.Fatalf("order %+v, carts %+v", o, f.carts)
	}
	if _, err := v.Create(ctx, vpsSpec); !errors.Is(err, cloud.ErrExists) || len(f.orders) != 1 {
		t.Fatalf("Create again = %v; orders %+v", err, f.orders)
	}
	clear(f.hidden)
	running(t, v, vpsSpec.Name)
	if len(f.Rebuilds[o.VPS]) != 1 {
		t.Errorf("rebuilds = %+v", f.Rebuilds)
	}
}

// TestVPSDeleteBeforeDelivery: a node deleted in flight is cancelled on
// delivery, never booted.
func TestVPSDeleteBeforeDelivery(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	v := f.provider()
	if _, err := v.Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	if err := v.Delete(ctx, vpsSpec.Name); err != nil {
		t.Fatal(err)
	}
	// A driver that didn't delete it cancels it as well.
	v = f.provider()
	for range 4 {
		if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateDeleting || n.Unbooted {
			t.Fatalf("Get = %+v, %v", n, err)
		}
	}
	o := lastOrder(f)
	if r := f.Renews[o.VPS]; len(r) != 1 || !r[0].DeleteAtExpiration || len(f.Rebuilds) != 0 {
		t.Errorf("renews %+v, rebuilds %+v", r, f.Rebuilds)
	}
	if n, err := f.provider().Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateDeleting || n.Unbooted {
		t.Errorf("Get after restart = %+v, %v", n, err)
	}
}

// TestVPSDeleteUnbooted: a delivered VPS deleted before its boot stays
// unbooted.
func TestVPSDeleteUnbooted(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	if _, err := f.provider().Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	f.deliver(lastOrder(f))
	v := f.provider()
	if err := v.Delete(ctx, vpsSpec.Name); err != nil {
		t.Fatal(err)
	}
	for _, v := range []*VPS{v, f.provider()} {
		if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateDeleting || n.Unbooted {
			t.Errorf("Get = %+v, %v", n, err)
		}
		if _, err := v.Create(ctx, vpsSpec); !errors.Is(err, cloud.ErrExists) || len(f.Rebuilds) != 0 {
			t.Errorf("Create = %v, rebuilds %+v", err, f.Rebuilds)
		}
	}
}

// TestVPSUndetailed: an order delivered whose details name no VPS fails.
func TestVPSUndetailed(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	f.undetailed = true
	v := f.provider()
	if _, err := v.Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	for range 4 {
		if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateProvisioning {
			t.Fatalf("Get = %+v, %v", n, err)
		}
	}
	v.now = func() time.Time { return now.Add(2 * orderGrace) }
	if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateFailed {
		t.Errorf("Get past the grace = %+v, %v", n, err)
	}
}

// TestVPSCancelFails: a delete whose cancel fails says so, again, until
// the cancel goes through.
func TestVPSCancelFails(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	if _, err := f.provider().Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	o := lastOrder(f)
	f.deliver(o)
	renew := f.vpses[o.VPS].Info.Renew
	f.vpses[o.VPS].Info.Renew = nil
	v := f.provider()
	for range 2 {
		if err := v.Delete(ctx, vpsSpec.Name); err == nil {
			t.Fatal("Delete without a renewal to cancel succeeded")
		}
		if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateProvisioning || n.Unbooted {
			t.Fatalf("Get = %+v, %v", n, err)
		}
	}
	f.vpses[o.VPS].Info.Renew = renew
	if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateDeleting || len(f.Renews[o.VPS]) != 1 || len(f.Rebuilds) != 0 {
		t.Errorf("Get = %+v, %v; renews %+v, rebuilds %+v", n, err, f.Renews, f.Rebuilds)
	}
}

// TestVPSKeepsInFlight: an order in flight keeps its record.
func TestVPSKeepsInFlight(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	f.lag = true
	if _, err := f.provider().Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	later := f.provider()
	later.now = func() time.Time { return now.Add(20 * 24 * time.Hour) }
	for range 3 {
		if n, err := later.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateProvisioning {
			t.Fatalf("Get = %+v, %v", n, err)
		}
	}
	for _, c := range f.carts {
		if r, ok := parseRecord(c.Description); ok && r.order != 0 && !c.Expire.Equal(now.Add(20*24*time.Hour+cartTTL)) {
			t.Errorf("record expires %s", c.Expire)
		}
	}
}

// TestVPSUnmatchedOrder: an order checked out that recovery can't match
// fails, and its delete keeps its carts for a later match.
func TestVPSUnmatchedOrder(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	f.failRecords = 1
	if _, err := f.provider().Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	o := lastOrder(f)
	dc := o.DC
	o.DC = "elsewhere"
	v := f.provider()
	v.now = func() time.Time { return now.Add(2 * orderGrace) }
	if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateFailed {
		t.Fatalf("Get = %+v, %v", n, err)
	}
	if err := v.Delete(ctx, vpsSpec.Name); err != nil {
		t.Fatal(err)
	}
	if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateDeleting || len(f.carts) == 0 {
		t.Fatalf("Get after Delete = %+v, %v; carts %+v", n, err, f.carts)
	}
	o.DC = dc
	for range 4 {
		if n, err := v.Get(ctx, vpsSpec.Name); err != nil || n.State != cloud.StateDeleting {
			t.Fatalf("Get matched = %+v, %v", n, err)
		}
	}
	if r := f.Renews[o.VPS]; len(r) != 1 || !r[0].DeleteAtExpiration || len(f.Rebuilds) != 0 {
		t.Errorf("renews %+v, rebuilds %+v", r, f.Rebuilds)
	}
}

// TestVPSRenameRetry: a rename that fails is retried without another
// rebuild.
func TestVPSRenameRetry(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	f.failRenames = 3
	v := f.provider()
	if _, err := v.Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	running(t, v, vpsSpec.Name)
	sn := lastOrder(f).VPS
	if len(f.Rebuilds[sn]) != 1 || f.vpses[sn].DisplayName != managedPrefix+vpsSpec.Name {
		t.Errorf("rebuilds %+v, displayName %q", f.Rebuilds[sn], f.vpses[sn].DisplayName)
	}
}

// TestVPSForeignErrors: a VPS not the fleet's can't fail List; one of the
// fleet's can.
func TestVPSForeignErrors(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	for id := range int64(2) {
		f.orders[id+1] = &fakeOrder{ID: id + 1}
		f.deliver(f.orders[id+1])
	}
	f.expired["vps-1.vps.ovh.us"] = true
	f.failing["vps-2.vps.ovh.us"] = true
	v := f.provider()
	if ns, err := v.List(ctx); err != nil || len(ns) != 0 {
		t.Fatalf("List = %+v, %v", ns, err)
	}
	if _, err := v.Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	running(t, v, vpsSpec.Name)
	f.failing[lastOrder(f).VPS] = true
	if _, err := v.List(ctx); err == nil {
		t.Error("List with the fleet's VPS failing succeeded")
	}
}

// TestVPSExpired: past its term, a VPS that answers as expired is gone,
// with its records.
func TestVPSExpired(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	v := f.provider()
	if _, err := v.Create(ctx, vpsSpec); err != nil {
		t.Fatal(err)
	}
	running(t, v, vpsSpec.Name)
	if err := v.Delete(ctx, vpsSpec.Name); err != nil {
		t.Fatal(err)
	}
	f.expired[lastOrder(f).VPS] = true
	v.now = func() time.Time { return now.Add(cloud.Month + 24*time.Hour) }
	if ns, err := v.List(ctx); err != nil || len(ns) != 0 || len(f.carts) != 0 {
		t.Errorf("List = %+v, %v; carts %+v", ns, err, f.carts)
	}
}

// TestVPSOptions: a plan is ordered with Linux on local storage, the stock
// counted, whatever the other options cost.
func TestVPSOptions(t *testing.T) {
	var p vpsCatalogPlan
	var addons map[string][]vpsPricing
	if err := errors.Join(
		json.Unmarshal([]byte(`{"planCode": "p", "pricings": [{"capacities": ["renew"], "mode": "default", "price": 100, "repeat": {"min": 1}}],
			"addonFamilies": [
			 {"name": "os", "mandatory": true, "addons": ["option-windows-p", "option-linux"]},
			 {"name": "automatedBackup", "mandatory": true, "addons": ["option-backup-b", "option-backup-a"]},
			 {"name": "storage", "mandatory": true, "addons": ["option-storage-remote-2027", "option-storage-local-p"]}]}`), &p),
		json.Unmarshal([]byte(`{
			"option-windows-p": [{"capacities": ["renew"], "mode": "default", "price": 0}],
			"option-linux": [{"capacities": ["renew"], "mode": "default", "price": 0}],
			"option-backup-b": [{"capacities": ["renew"], "mode": "default", "price": 0}],
			"option-backup-a": [{"capacities": ["renew"], "mode": "default", "price": 0}],
			"option-storage-remote-2027": [{"capacities": ["renew"], "mode": "default", "price": 0}],
			"option-storage-local-p": [{"capacities": ["renew"], "mode": "default", "price": 5}]}`), &addons),
	); err != nil {
		t.Fatal(err)
	}
	terms, options := vpsTermsOf(p, addons, func(n int64) cloud.Money { return cloud.Money{Amount: float64(n), Currency: "USD"} })
	if len(terms) != 1 || terms[0].Rate.Amount != 105 || !slices.Equal(options[monthly], []string{"option-linux", "option-backup-a", "option-storage-local-p"}) {
		t.Errorf("terms %+v, options %v", terms, options)
	}
}

// TestOrderingsClaims: a name's records all claim their orders; the oldest
// is the name's.
func TestOrderingsClaims(t *testing.T) {
	f := newFakeVPSAPI(t)
	r := record{name: "a", plan: vpsSpec.Plan, location: vpsSpec.Location, term: monthly}
	for i, order := range []int64{3, 5} {
		r.order = order
		id := fmt.Sprintf("cart-%d", i)
		f.carts[id] = &fakeCart{ID: id, Description: r.description(), Expire: now.Add(cartTTL), Assigned: true, Config: map[string]string{}}
	}
	os, err := f.provider().orderings(context.Background())
	if err != nil || os["a"] == nil || os["a"].rec.order != 3 || !slices.Equal(slices.Sorted(slices.Values(os["a"].claims)), []int64{3, 5}) {
		t.Errorf("orderings = %+v, %v", os["a"], err)
	}
}

func TestVPSUnmanaged(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	f.orders[1] = &fakeOrder{ID: 1}
	f.deliver(f.orders[1])
	v := f.provider()
	ns, err := v.List(ctx)
	if err != nil || len(ns) != 1 {
		t.Fatalf("List = %+v, %v", ns, err)
	}
	if n := ns[0]; n.ID != "vps-1.vps.ovh.us" || n.Name != n.ID || n.Managed || n.State != cloud.StateRunning || n.Location != "US-EAST-VA" {
		t.Errorf("node = %+v", n)
	}
	if err := v.Delete(ctx, ns[0].ID); !errors.Is(err, cloud.ErrUnmanaged) {
		t.Errorf("Delete unmanaged = %v", err)
	}
	if _, err := v.SetLabels(ctx, ns[0].ID, map[string]string{"a": "b"}); !errors.Is(err, cloud.ErrUnsupported) {
		t.Errorf("SetLabels = %v", err)
	}
}

// dryRun fills spec's cart and quotes it, then drops the cart.
func dryRun(ctx context.Context, v *VPS, spec cloud.NodeSpec) (cloud.Money, purchase, error) {
	p, err := v.prepare(ctx, spec, monthly, osName(spec.Image))
	if err != nil {
		return cloud.Money{}, p, err
	}
	c, err := v.fill(ctx, p)
	if err != nil {
		return cloud.Money{}, p, err
	}
	q, err := v.quote(ctx, c)
	return q, p, errors.Join(err, v.dropCarts(ctx, []cart{c}))
}

func TestVPSQuote(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	v := f.provider()
	q, p, err := dryRun(ctx, v, vpsSpec)
	if err != nil || q != usd(5.35) || !near(p.limit, usd(5.35)) || len(f.carts) != 0 || len(f.orders) != 0 {
		t.Fatalf("dry run = %v, %+v, %v; carts %v", q, p, err, f.carts)
	}
	// Two months' first payment isn't the offer's: the price changed, and
	// the catalog is read again.
	f.quote = 10.70
	if _, err := v.Create(ctx, vpsSpec); !errors.Is(err, cloud.ErrPriceChanged) || !strings.Contains(err.Error(), "quotes 10.70 USD") {
		t.Errorf("Create past the quote = %v", err)
	}
	if len(f.orders) != 0 || len(f.carts) != 0 {
		t.Errorf("orders %+v, carts %+v", f.orders, f.carts)
	}
	read := f.catalogs
	if _, err := v.Catalog(ctx); err != nil || f.catalogs != read+1 {
		t.Errorf("Catalog after the refusal = %v, %d reads, want %d", err, f.catalogs, read+1)
	}
}

// TestVPSQuoteCassette: OVH quoted the offer's price for a filled cart,
// which went unpaid.
func TestVPSQuoteCassette(t *testing.T) {
	v, pl := replayVPS(t, "ovh-us", "testdata/vps_quote.json")
	q, p, err := dryRun(context.Background(), v, vpsSpec)
	if err != nil || !near(q, usd(5.35)) || !near(p.limit, usd(5.35)) {
		t.Fatalf("dry run = %v, %+v, %v", q, p, err)
	}
	for _, r := range pl.Requests {
		if r.Method == "POST" && strings.HasSuffix(r.URL, "/checkout") {
			t.Errorf("checked out: %s", r.URL)
		}
	}
	if last := pl.Requests[len(pl.Requests)-1]; last.Method != "DELETE" {
		t.Errorf("last request %s %s, want the cart's DELETE", last.Method, last.URL)
	}
}

func TestVPSCreateRefusals(t *testing.T) {
	ctx := context.Background()
	f := newFakeVPSAPI(t)
	v := f.provider()
	for _, tc := range []struct {
		name string
		edit func(*cloud.NodeSpec)
		want error
	}{
		{"prepaid", func(s *cloud.NodeSpec) { s.Term = upfront6 }, cloud.ErrUnsupported},
		{"two keys and a script", func(s *cloud.NodeSpec) {
			s.SSHKeys, s.UserData = []string{cloudtest.SSHKey, cloudtest.SSHKey}, []byte("#!/bin/sh\n")
		}, cloud.ErrUnsupported},
		{"ipv6-only", func(s *cloud.NodeSpec) { s.NoIPv4 = true }, cloud.ErrUnsupported},
		{"long name", func(s *cloud.NodeSpec) { s.Name = strings.Repeat("n", maxDisplayName) }, cloud.ErrUnsupported},
		{"sold out", func(s *cloud.NodeSpec) { s.Location = "US-WEST-OR" }, cloud.ErrSoldOut},
		{"apac", func(s *cloud.NodeSpec) { s.Plan, s.Location = "vps-2027-model2-ca", "SGP" }, cloud.ErrNotFound},
		{"image", func(s *cloud.NodeSpec) { s.Image = "Windows" }, cloud.ErrNotFound},
	} {
		spec := vpsSpec
		tc.edit(&spec)
		if _, err := v.Create(ctx, spec); !errors.Is(err, tc.want) {
			t.Errorf("%s: Create = %v, want %v", tc.name, err, tc.want)
		}
	}
	if len(f.orders) != 0 || len(f.carts) != 0 {
		t.Errorf("orders %+v, carts %+v", f.orders, f.carts)
	}
}

func TestPostInstall(t *testing.T) {
	keys := []string{cloudtest.SSHKey, "ssh-ed25519 AAAAsecond a # comment"}
	if s := postInstall([]byte("#!/bin/sh\necho hi\n"), keys[:1]); s != "#!/bin/sh\necho hi\n" {
		t.Errorf("script = %q", s)
	}
	if s := postInstall(nil, keys[:1]); s != "" {
		t.Errorf("no user data = %q", s)
	}
	data := []byte("#cloud-config\nruncmd: [\"echo 'hi'\"]\n")
	s := postInstall(data, keys[:1])
	enc := base64.StdEncoding.EncodeToString(data)
	if !strings.HasPrefix(s, "#!/bin/sh\n") || !strings.Contains(s, "echo '"+enc+"' | base64 -d") || !strings.Contains(s, "cloud-init clean --logs --reboot") ||
		strings.Contains(s, ">>") {
		t.Errorf("script = %q", s)
	}
	// Keys past the rebuild's one go in the seed's meta-data.
	meta := base64.StdEncoding.EncodeToString([]byte(`public-keys: ["` + keys[0] + `","` + keys[1] + `"]` + "\n"))
	for _, d := range [][]byte{data, nil} {
		if s := postInstall(d, keys); !strings.Contains(s, "echo '"+meta+"' | base64 -d >>\"$seed/meta-data\"") {
			t.Errorf("script for %q = %q", d, s)
		}
	}
	if s := postInstall(nil, keys); !strings.Contains(s, base64.StdEncoding.EncodeToString([]byte("#cloud-config\n"))) {
		t.Errorf("script = %q", s)
	}
}

func TestRecord(t *testing.T) {
	r := record{name: "milp-1765450000-3", plan: "vps-2027-model1-ca", location: "US-EAST-VA", term: monthly, order: 42}
	if d := r.description(); d != "strims/milp-1765450000-3/vps-2027-model1-ca/US-EAST-VA/monthly/42" {
		t.Errorf("description = %q", d)
	}
	if got, ok := parseRecord(r.description()); !ok || got != r {
		t.Errorf("parseRecord = %+v, %v", got, ok)
	}
	for _, d := range []string{"", "strims/", "strims/a/b/c", "strims/a/b/c/d/x", "other/a/b/c/d"} {
		if _, ok := parseRecord(d); ok {
			t.Errorf("parseRecord(%q) ok", d)
		}
	}
}
