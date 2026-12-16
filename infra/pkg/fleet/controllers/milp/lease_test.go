// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package milp

import (
	"bytes"
	"context"
	"math"
	"math/rand/v2"
	"slices"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

func usd(a float64) cloud.Money { return cloud.Money{Amount: a, Currency: "USD"} }

var (
	monthly = cloud.Term{Name: "monthly", Rate: usd(10), Increment: cloud.Month, Commitment: cloud.Month, Notice: 24 * time.Hour}
	hourly  = cloud.Term{Name: "hourly", Rate: usd(0.2), Increment: time.Hour, Commitment: time.Hour}
	capped  = cloud.Term{Name: "hourly", Rate: usd(0.1), Increment: time.Hour, Commitment: time.Hour, Cap: &cloud.Money{Amount: 50, Currency: "USD"}}
)

// market sells one plan at London on term t, orderable while open is,
// its egress billed as traffic says, within quotas.
type market struct {
	name    string
	plan    cloud.Plan
	t       cloud.Term
	open    *bool
	traffic cloud.Traffic
	quotas  []cloud.Quota
}

func sells(name string, mbps float64, t cloud.Term) *market {
	return &market{name: name, plan: cloud.Plan{ID: name, Kind: cloud.KindCloud, CPUs: 2, EgressMbps: mbps}, t: t}
}

func (m *market) Name() string { return m.name }

func (m *market) Catalog(context.Context) (*cloud.Catalog, error) {
	lat, lng := geo.London.Coords()
	return &cloud.Catalog{
		AsOf: t0, Plans: []cloud.Plan{m.plan}, Locations: []cloud.Location{{ID: "l", Lat: lat, Lng: lng}},
		Offers: []cloud.Offer{{Plan: m.plan.ID, Location: "l", Terms: []cloud.Term{m.t}, Traffic: m.traffic}},
	}, nil
}

func (m *market) Availability(context.Context) (*cloud.Availability, error) {
	av := &cloud.Availability{Quotas: m.quotas}
	if m.open == nil || *m.open {
		av.Orderable = []cloud.PlanAt{{Plan: m.plan.ID, Location: "l"}}
	}
	return av, nil
}

func (m *market) Usage(context.Context) (*cloud.Usage, error) { return nil, cloud.ErrUnsupported }

type env struct {
	now time.Time
	as  *fleet.Accounts
	tel *fleet.Telemetry
}

func newEnv(now time.Time, ms ...*market) *env {
	as := &fleet.Accounts{FX: cloud.FX{Base: "USD"}}
	for _, m := range ms {
		as.List = append(as.List, m)
	}
	return &env{now: now, as: as, tel: &fleet.Telemetry{AsOf: now}}
}

func (e *env) Now() time.Time              { return e.now }
func (e *env) Accounts() *fleet.Accounts   { return e.as }
func (e *env) Telemetry() *fleet.Telemetry { return e.tel }
func (e *env) Price() cloud.Money          { return usd(0.01) }
func (e *env) Rand() *rand.Rand            { return rand.New(rand.NewPCG(1, 2)) }
func (e *env) Oracle() fleet.Oracle        { return nil }

// leasing is a controller planning leases over a month, its history hours
// of London's supply at mbps(hour); it skips the test without HiGHS.
func leasing(t *testing.T, hours int, mbps func(int) float64) *Controller {
	t.Helper()
	c := New()
	if err := c.solver(); err != nil {
		t.Skip(err)
	}
	c.Lease = cloud.Month
	for h := range hours {
		c.usage.add(t0.Add(time.Duration(h)*time.Hour), map[geo.City]float64{geo.London: mbps(h)}, c.Lease)
	}
	return c
}

func (c *Controller) viewOf(t *testing.T, e *env) *fleet.View {
	t.Helper()
	c.viewer.MaxCommitment = max(c.Horizon, c.Lease)
	v, err := c.viewer.View(context.Background(), e)
	if err != nil {
		t.Fatal(err)
	}
	return v
}

func bought(lp *leasePlan, plan string) []fleet.Buy {
	var out []fleet.Buy
	for _, b := range lp.buys {
		if b.Spec.Plan == plan {
			out = append(out, b)
		}
	}
	return out
}

// TestLeaseHoldsBaseLoad: a month lease holds a supply drawn every hour,
// and hourly nodes serve one drawn in a few.
func TestLeaseHoldsBaseLoad(t *testing.T) {
	for _, tc := range []struct {
		name string
		mbps func(int) float64
		want int
	}{
		{"every hour", func(int) float64 { return 500 }, 1},
		{"peaks", func(h int) float64 {
			if h%50 == 0 {
				return 500
			}
			return 0
		}, 0},
		{"too little history", func(int) float64 { return 500 }, 0},
	} {
		hours := 100
		if tc.name == "too little history" {
			hours = 48
		}
		c := leasing(t, hours, tc.mbps)
		now := t0.Add(time.Duration(hours) * time.Hour)
		e := newEnv(now, sells("v", 1000, monthly), sells("h", 250, hourly))
		lp, err := c.leaseSolve(context.Background(), e, c.viewOf(t, e), now)
		if err != nil {
			t.Fatal(err)
		}
		vs := bought(lp, "v")
		if len(vs) != tc.want || len(bought(lp, "h")) != 0 {
			t.Errorf("%s: bought %+v, want %d of v", tc.name, lp.buys, tc.want)
		}
		for _, b := range vs {
			if _, held := lp.ordered[b.Spec.Name]; b.Spec.Term != "monthly" || !held {
				t.Errorf("%s: buy %+v unheld or off its term", tc.name, b)
			}
		}
	}
}

// TestLeaseSnipes: a capped offering turning orderable plans a lease at
// once, which buys and holds it.
func TestLeaseSnipes(t *testing.T) {
	c := leasing(t, 100, func(int) float64 { return 300 })
	now := t0.Add(100 * time.Hour)
	open := false
	cx := sells("c", 400, capped)
	cx.open = &open
	e := newEnv(now, sells("h", 250, hourly), cx)
	v := c.viewOf(t, e)
	if !c.leaseDue(v, now) {
		t.Fatal("no lease plan due at first")
	}
	lp, err := c.leaseSolve(context.Background(), e, v, now)
	if err != nil {
		t.Fatal(err)
	}
	c.lease = lp
	if len(lp.buys) != 0 || c.leaseDue(v, now.Add(time.Minute)) {
		t.Fatalf("sold out: bought %+v, due %v", lp.buys, c.leaseDue(v, now.Add(time.Minute)))
	}
	open = true
	v = c.viewOf(t, e)
	if !c.leaseDue(v, now.Add(time.Minute)) {
		t.Fatal("an orderable capped offering didn't plan a lease")
	}
	if lp, err = c.leaseSolve(context.Background(), e, v, now.Add(time.Minute)); err != nil {
		t.Fatal(err)
	}
	c.lease = lp
	cs := bought(lp, "c")
	if len(cs) != 1 || cs[0].Spec.Term != "hourly" {
		t.Fatalf("bought %+v, want one c", lp.buys)
	}
	r := relay("n", cloud.StateRunning, true)
	r.Name = cs[0].Spec.Name
	if !c.held(r) {
		t.Error("the bought node isn't held")
	}
	// Before it shows, the next plan carries its buy and doesn't buy again.
	if lp, err = c.leaseSolve(context.Background(), e, v, now.Add(2*time.Minute)); err != nil {
		t.Fatal(err)
	}
	if got := bought(lp, "c"); len(got) != 1 || got[0].Spec.Name != cs[0].Spec.Name {
		t.Errorf("while pending, bought %+v", lp.buys)
	}
	// Past its lead time and Grace, it no longer stands for supply, however
	// often a plan carried it.
	c.lease = lp
	if lp, err = c.leaseSolve(context.Background(), e, v, now.Add(time.Minute+c.LeadTime[cloud.KindCloud]+c.Grace)); err != nil {
		t.Fatal(err)
	}
	if got := bought(lp, "c"); len(got) != 1 || got[0].Spec.Name == cs[0].Spec.Name {
		t.Errorf("past its lead time, bought %+v", lp.buys)
	}
}

// TestLetsLeasesGo: an unheld relay with notice is cancelled ahead of it
// and serves on until Wind before its end; one billed monthly without
// notice goes within Wind of its end; held relays stay.
func TestLetsLeasesGo(t *testing.T) {
	c := New()
	c.Lease = cloud.Month
	now := t0.Add(100 * time.Hour)
	on := func(node string, tm cloud.Term, state cloud.State, paid time.Duration) *fleet.RelayView {
		r := relay(node, state, true)
		r.Offering, r.PaidThrough = &fleet.Offering{Term: tm}, now.Add(paid)
		return r
	}
	noNotice := monthly
	noNotice.Notice = 0
	rs := []*fleet.RelayView{
		on("due", monthly, cloud.StateRunning, 29*time.Hour),
		on("early", monthly, cloud.StateRunning, 40*time.Hour),
		on("held", monthly, cloud.StateRunning, 29*time.Hour),
		on("out", monthly, cloud.StateDeleting, 2*time.Hour),
		on("ending", monthly, cloud.StateDeleting, 20*time.Minute),
		on("month-end", noNotice, cloud.StateRunning, 20*time.Minute),
		on("month", noNotice, cloud.StateRunning, 40*time.Minute),
		on("cx-held", capped, cloud.StateRunning, time.Minute),
		on("cx", capped, cloud.StateRunning, time.Minute),
	}
	c.plan = &plan{flows: map[fleet.SwarmID]map[geo.City]float64{}, keep: map[fleet.RelayID]bool{}, viewers: map[fleet.SwarmID]float64{}}
	for _, r := range rs {
		c.plan.keep[r.ID] = false
	}
	c.lease = &leasePlan{hold: map[fleet.RelayID]bool{rs[2].ID: true, rs[7].ID: true}}
	d := c.apply(now, view(rs...))
	names := func(m map[fleet.RelayID]bool) []string {
		var out []string
		for _, r := range rs {
			if m[r.ID] {
				out = append(out, r.ID.Node)
			}
		}
		return out
	}
	if got, want := names(d.Cancel), []string{"due"}; !slices.Equal(got, want) {
		t.Errorf("cancelled %v, want %v", got, want)
	}
	if got, want := names(d.Keep), []string{"due", "early", "held", "out", "ending", "month", "cx-held"}; !slices.Equal(got, want) {
		t.Errorf("kept %v, want %v", got, want)
	}
	if got, want := names(d.Routed), []string{"due", "early", "held", "out", "month", "cx-held"}; !slices.Equal(got, want) {
		t.Errorf("routed %v, want %v", got, want)
	}
}

// TestLeaseOff: without Lease, milp leaves month terms out and records no
// history; with it, a step records an hour, which a restart keeps.
func TestLeaseOff(t *testing.T) {
	for _, lease := range []time.Duration{0, cloud.Month} {
		c := New()
		if err := c.solver(); err != nil {
			t.Skip(err)
		}
		c.Lease, c.Floor = lease, nil
		e := newEnv(t0, sells("v", 1000, monthly), sells("h", 250, hourly))
		d, err := c.Step(context.Background(), e)
		if err != nil {
			t.Fatal(err)
		}
		if len(d.Buys) != 0 || len(d.Cancel) != 0 {
			t.Errorf("Lease %s: desired %+v", lease, d)
		}
		if want := max(time.Hour, lease); c.viewer.MaxCommitment != want {
			t.Errorf("Lease %s: MaxCommitment %s, want %s", lease, c.viewer.MaxCommitment, want)
		}
		b, err := c.Save()
		if err != nil {
			t.Fatal(err)
		}
		r := New()
		if err := r.Load(b); err != nil {
			t.Fatal(err)
		}
		want := 0
		if lease > 0 {
			want = 1
		}
		if c.usage.observed() != want || r.usage.observed() != want || bytes.Contains(b, []byte(`"usage"`)) != (lease > 0) {
			t.Errorf("Lease %s: %d hours, %d restored, saved %s", lease, c.usage.observed(), r.usage.observed(), b)
		}
	}
}

func TestUsageBlocks(t *testing.T) {
	u := &usage{}
	for h := range 100 {
		u.add(t0.Add(time.Duration(h)*time.Hour), map[geo.City]float64{geo.London: float64(h)}, 50*time.Hour)
	}
	if len(u.Hours) != 50 || !u.Start.Equal(t0.Add(50*time.Hour)) {
		t.Fatalf("kept %d hours from %s", len(u.Hours), u.Start)
	}
	bs := u.blocks(geo.London.Name())
	if len(bs) != len(leaseShares) || bs[0].level != 99 || bs[len(bs)-1].share != 1 || bs[len(bs)-1].level != 61 {
		t.Errorf("blocks %+v", bs)
	}
	own := 0.0
	for _, b := range bs {
		own += b.own
	}
	if own != 1 || u.blocks("Nowhere") != nil {
		t.Errorf("blocks own %v of the hours", own)
	}
}

func TestCovering(t *testing.T) {
	cities := []geo.City{geo.London, geo.Frankfurt, geo.Tokyo}
	flows := map[geo.City]float64{geo.London: 600, geo.Frankfurt: 600}
	eta := map[geo.City]float64{geo.London: 1, geo.Frankfurt: 0.5}
	got := covering(flows, eta, 600, cities)
	// 600 + 0.5×600 covers 900 of 600: each hub sends two thirds.
	if len(got) != 2 || math.Abs(got[geo.London]-400) > 1e-9 || math.Abs(got[geo.Frankfurt]-400) > 1e-9 {
		t.Errorf("past the need, supply %v, want 400 from each", got)
	}
	if got := covering(flows, eta, 1000, cities); got[geo.London] != 600 || got[geo.Frankfurt] != 600 {
		t.Errorf("short of the need, supply %v, want the flows", got)
	}
}

func TestLeasePendingSurvivesSellOut(t *testing.T) {
	c := leasing(t, 100, func(int) float64 { return 300 })
	now := t0.Add(100 * time.Hour)
	open := true
	cx := sells("c", 400, capped)
	cx.open = &open
	e := newEnv(now, sells("h", 250, hourly), cx)
	lp, err := c.leaseSolve(context.Background(), e, c.viewOf(t, e), now)
	if err != nil {
		t.Fatal(err)
	}
	if len(lp.buys) != 1 {
		t.Fatalf("initial buys %+v, want 1", lp.buys)
	}
	c.lease = lp
	// The offer sells out right after ordering, before the node appears in v.Relays.
	open = false
	lp2, err := c.leaseSolve(context.Background(), e, c.viewOf(t, e), now.Add(time.Minute))
	if err != nil {
		t.Fatal(err)
	}
	if len(lp2.buys) != 1 || lp2.buys[0].Spec.Name != lp.buys[0].Spec.Name {
		t.Errorf("after sell-out, buys = %+v, want pending %s retained", lp2.buys, lp.buys[0].Spec.Name)
	}
	if _, ok := lp2.ordered[lp.buys[0].Spec.Name]; !ok {
		t.Errorf("after sell-out, pending buy dropped from ordered")
	}
}

func TestLeaseWarmupHoldsExistingLeases(t *testing.T) {
	c := leasing(t, 10, func(int) float64 { return 500 })
	now := t0.Add(10 * time.Hour)
	e := newEnv(now, sells("v", 1000, monthly))
	lp, err := c.leaseSolve(context.Background(), e, c.viewOf(t, e), now)
	if err != nil {
		t.Fatal(err)
	}
	c.lease = lp
	r := relay("due", cloud.StateRunning, true)
	r.Offering = &fleet.Offering{Term: monthly}
	r.PaidThrough = now.Add(29 * time.Hour)
	c.plan = &plan{flows: map[fleet.SwarmID]map[geo.City]float64{}, keep: map[fleet.RelayID]bool{r.ID: false}, viewers: map[fleet.SwarmID]float64{}}
	d := c.apply(now, view(r))
	if d.Cancel[r.ID] || !d.Keep[r.ID] || !d.Routed[r.ID] {
		t.Errorf("during warmup: cancel=%v keep=%v routed=%v, want false/true/true", d.Cancel[r.ID], d.Keep[r.ID], d.Routed[r.ID])
	}
}
