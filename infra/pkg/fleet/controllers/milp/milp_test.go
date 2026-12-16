// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package milp

import (
	"cmp"
	"context"
	"maps"
	"math"
	"slices"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

var t0 = time.Date(2027, 1, 4, 0, 0, 0, 0, time.UTC)

// relay is a relay at account a's location l on a cloud plan, ordered at
// t0 and paid an hour.
func relay(node string, state cloud.State, serving bool) *fleet.RelayView {
	return &fleet.RelayView{
		RelayReport: fleet.RelayReport{
			ID: fleet.RelayID{Account: "a", Node: node}, Location: "l", State: state, Serving: serving,
			CreatedAt: t0, PaidThrough: t0.Add(time.Hour),
		},
		Plan: cloud.Plan{Kind: cloud.KindCloud}, CapacityMbps: 1000,
	}
}

func view(rs ...*fleet.RelayView) *fleet.View {
	v := &fleet.View{Telemetry: &fleet.Telemetry{}, Relays: map[fleet.RelayID]*fleet.RelayView{}}
	for _, r := range rs {
		v.Relays[r.ID] = r
		v.Telemetry.Relays = append(v.Telemetry.Relays, r.RelayReport)
	}
	return v
}

func TestCounts(t *testing.T) {
	c := New()
	measured := relay("m", cloud.StateProvisioning, false)
	measured.Offering = &fleet.Offering{Offer: cloud.Offer{LeadTime: cloud.LeadTime{P50: 20 * time.Minute, P95: time.Hour}}}
	for _, tc := range []struct {
		name  string
		r     *fleet.RelayView
		after time.Duration
		want  bool
	}{
		{"serving", relay("r", cloud.StateRunning, true), 48 * time.Hour, true},
		{"provisioning within the kind's p95 and grace", relay("r", cloud.StateProvisioning, false), 24 * time.Minute, true},
		{"provisioning past them", relay("r", cloud.StateProvisioning, false), 25 * time.Minute, false},
		{"running within them", relay("r", cloud.StateRunning, false), 24 * time.Minute, true},
		{"running, not serving, past them", relay("r", cloud.StateRunning, false), 25 * time.Minute, false},
		{"within the offer's p95 and grace", measured, 79 * time.Minute, true},
		{"past the offer's p95 and grace", measured, 80 * time.Minute, false},
		{"failed", relay("r", cloud.StateFailed, false), time.Minute, false},
		{"deleting", relay("r", cloud.StateDeleting, false), time.Minute, false},
		{"deleting, reported serving", relay("r", cloud.StateDeleting, true), time.Minute, false},
	} {
		if got := c.counts(tc.r, t0.Add(tc.after)); got != tc.want {
			t.Errorf("%s: counts %v, want %v", tc.name, got, tc.want)
		}
	}
}

func TestApplyRetiresWhatDoesNotCount(t *testing.T) {
	c := New()
	ok := relay("ok", cloud.StateRunning, true)
	stuck := relay("stuck", cloud.StateProvisioning, false)
	dark := relay("dark", cloud.StateRunning, false)
	in := relay("in", cloud.StateProvisioning, false)
	fresh := relay("fresh", cloud.StateProvisioning, false)
	fresh.CreatedAt, fresh.PaidThrough = t0.Add(55*time.Minute), t0.Add(115*time.Minute)
	v := view(ok, stuck, dark, in, fresh)
	v.Telemetry.Swarms = []fleet.SwarmReport{{ID: "s", BitrateMbps: 5, Ingress: &in.ID, Relays: []fleet.RelayID{dark.ID},
		Viewers: []fleet.PlaceCount{{Place: ok.Place, N: 10}}}}
	c.plan = &plan{
		flows: map[fleet.SwarmID]map[geo.City]float64{"s": {0: 20}}, keep: map[fleet.RelayID]bool{ok.ID: true},
		viewers: map[fleet.SwarmID]float64{"s": 10},
	}
	ids := func(m map[fleet.RelayID]bool) []string {
		var out []string
		for _, id := range slices.SortedFunc(maps.Keys(m), func(a, b fleet.RelayID) int { return cmp.Compare(a.Node, b.Node) }) {
			out = append(out, id.Node)
		}
		return out
	}
	d := c.apply(t0.Add(30*time.Minute), v)
	if got := ids(d.Keep); !slices.Equal(got, []string{"dark", "fresh", "in", "ok", "stuck"}) {
		t.Errorf("before their paid time, kept %v", got)
	}
	if got := ids(d.Routed); !slices.Equal(got, []string{"ok"}) {
		t.Errorf("routed %v", got)
	}
	if got := d.Swarms["s"]; !slices.Equal(got, []fleet.RelayID{ok.ID}) {
		t.Errorf("s on %v", got)
	}
	d = c.apply(t0.Add(58*time.Minute), v)
	if got := ids(d.Keep); !slices.Equal(got, []string{"fresh", "in", "ok"}) {
		t.Errorf("at their paid time, kept %v", got)
	}
}

func TestAvoid(t *testing.T) {
	c := New()
	at := func(account, loc string) *fleet.Offering {
		return &fleet.Offering{Account: account, Offer: cloud.Offer{Location: loc}}
	}
	check := func(c *Controller, when string, now time.Time, want bool) {
		t.Helper()
		if got := c.avoided(at("a", "l"), now); got != want {
			t.Errorf("%s: a's l avoided %v, want %v", when, got, want)
		}
		if c.avoided(at("a", "m"), now) || c.avoided(at("b", "l"), now) {
			t.Errorf("%s: another location avoided", when)
		}
	}
	c.shun(view(relay("stuck", cloud.StateProvisioning, false)), t0.Add(10*time.Minute))
	check(c, "within its window", t0.Add(10*time.Minute), false)
	c.shun(view(relay("stuck", cloud.StateProvisioning, false)), t0.Add(30*time.Minute))
	check(c, "past its window", t0.Add(30*time.Minute), true)
	c.shun(view(), t0.Add(60*time.Minute))
	check(c, "gone", t0.Add(89*time.Minute), true)
	b, err := c.Save()
	if err != nil {
		t.Fatal(err)
	}
	r := New()
	if err := r.Load(b); err != nil {
		t.Fatal(err)
	}
	check(r, "restarted", t0.Add(89*time.Minute), true)
	// A relay ordered since that serves shows a lead time's tail.
	later := relay("later", cloud.StateRunning, true)
	later.CreatedAt = t0.Add(5 * time.Minute)
	tail := New()
	tail.shun(view(relay("stuck", cloud.StateProvisioning, false), later), t0.Add(30*time.Minute))
	check(tail, "a tail", t0.Add(30*time.Minute), false)
	earlier := relay("earlier", cloud.StateRunning, true)
	earlier.CreatedAt = t0.Add(-time.Hour)
	tail.shun(view(relay("stuck", cloud.StateProvisioning, false), earlier), t0.Add(30*time.Minute))
	check(tail, "served only before", t0.Add(30*time.Minute), true)
	check(r, "after Avoid", t0.Add(90*time.Minute), false)
	e := New()
	if err := e.Load([]byte(`{"tracks": null, "avoid": null}`)); err != nil {
		t.Fatal(err)
	}
	e.shun(view(relay("stuck", cloud.StateProvisioning, false)), t0.Add(30*time.Minute))
	check(e, "loaded empty", t0.Add(30*time.Minute), true)
}

// TestObserveLearnsFromMeasuredRates moves a swarm's relay share toward its
// relays' egress over its viewers' stream, and leaves the share of a swarm
// whose stream rate no relay measures.
func TestObserveLearnsFromMeasuredRates(t *testing.T) {
	c := New()
	r := relay("r", cloud.StateRunning, true)
	r.Place = geo.At(geo.London)
	v := view(r)
	viewers := []fleet.PlaceCount{{Place: geo.At(geo.London), N: 10}}
	egress := []fleet.RelayRate{{Relay: r.ID, Mbps: 10}}
	v.Telemetry.Swarms = []fleet.SwarmReport{
		{ID: "measured", BitrateMbps: 4, Relays: []fleet.RelayID{r.ID}, Viewers: viewers, Egress: egress},
		{ID: "unmeasured", Relays: []fleet.RelayID{r.ID}, Viewers: viewers, Egress: egress},
	}
	c.observe(v, t0)
	c.observe(v, t0.Add(time.Minute))
	if s := c.tracks["measured"].Share; s >= c.RelayShare {
		t.Errorf("measured share %v, want below %v", s, c.RelayShare)
	}
	if s := c.tracks["unmeasured"].Share; s != c.RelayShare {
		t.Errorf("unmeasured share %v, want %v", s, c.RelayShare)
	}
}

func TestSolveKeepsSmallSwarmIngressRelay(t *testing.T) {
	c := New()
	if err := c.solver(); err != nil {
		t.Skip(err)
	}
	c.Floor = []string{"europe"}
	// Expensive existing ingress relay vs cheap offer in the same region,
	// carrying a swarm with 1 viewer (< MinViewers).
	expensive := cloud.Term{Name: "hourly", Rate: usd(10), Increment: time.Hour, Commitment: time.Hour}
	cheap := cloud.Term{Name: "hourly", Rate: usd(0.05), Increment: time.Hour, Commitment: time.Hour}
	e := newEnv(t0, sells("exp", 500, expensive), sells("cheap", 500, cheap))
	in := fleet.RelayID{Account: "exp", Node: "n1"}
	e.tel.Relays = []fleet.RelayReport{{
		ID: in, Name: "r1", Location: "l", Plan: "exp", Term: "hourly",
		State: cloud.StateRunning, Serving: true, CreatedAt: t0.Add(-2 * time.Hour), PaidThrough: t0,
	}}
	e.tel.Swarms = []fleet.SwarmReport{{
		ID: "s1", BitrateMbps: 5, Ingress: &in,
		Viewers: []fleet.PlaceCount{{Place: geo.At(geo.London), N: 1}},
	}}
	v := c.viewOf(t, e)
	p, err := c.solve(context.Background(), e, v)
	if err != nil {
		t.Fatal(err)
	}
	if !p.keep[in] {
		t.Errorf("solve dropped ingress relay %v", in)
	}
	if len(p.buys) != 0 {
		t.Errorf("solve bought %+v despite ingress relay covering europe floor", p.buys)
	}
}

func TestCostsConvertFXAndGuardInf(t *testing.T) {
	c := New()
	eur := func(a float64) cloud.Money { return cloud.Money{Amount: a, Currency: "EUR"} }
	term := cloud.Term{Name: "hourly", Rate: eur(1), Increment: time.Hour, Commitment: time.Hour, Setup: eur(10)}
	m := sells("e", 500, term)
	e := newEnv(t0, m)
	e.as.FX = cloud.FX{Base: "USD", Rates: map[string]float64{"EUR": 2}}
	v := c.viewOf(t, e)
	if len(v.Offerings) != 1 {
		t.Fatalf("offerings %+v", v.Offerings)
	}
	// 1h rate (1 EUR) + setup (10 EUR) = 11 EUR = 22 USD, times 1.1 = 24.2 USD.
	if got, want := c.buyCost(v.Offerings[0], 1), 24.2; math.Abs(got-want) > 1e-9 {
		t.Errorf("buyCost = %v, want %v", got, want)
	}
	// +Inf PerMbps and 0 capacity must not produce NaN or +Inf in keepCost / keepHeld.
	r := relay("inf", cloud.StateRunning, true)
	r.CapacityMbps = 0
	r.Offering = &fleet.Offering{CapacityMbps: 0, PerMbps: math.Inf(1)}
	if got := c.keepCost(r, t0, 1); got != 0 || math.IsNaN(got) || math.IsInf(got, 0) {
		t.Errorf("keepCost = %v, want 0", got)
	}
	c.Lease = cloud.Month
	if got := c.keepHeld(r, t0); got != 0 || math.IsNaN(got) || math.IsInf(got, 0) {
		t.Errorf("keepHeld = %v, want 0", got)
	}
}

func TestApplyExhaustedRelayUncatalogedStoppedAndDrain(t *testing.T) {
	c := New()
	// r1 (700 Mbps budget at Util=0.7) is filled completely by big swarm s1;
	// small swarm s2 already on r1 must move to r2 instead of staying pinned to r1.
	r1 := relay("r1", cloud.StateRunning, true)
	r2 := relay("r2", cloud.StateRunning, true)
	uncat := relay("uncat", cloud.StateRunning, true)
	uncat.Uncataloged = true
	uncat.CapacityMbps = 0
	stopped := relay("stopped", cloud.StateStopped, false)
	earlyHourly := relay("early", cloud.StateRunning, true)
	earlyHourly.PaidThrough = t0.Add(30 * time.Minute)
	drainingHourly := relay("drain", cloud.StateRunning, true)
	drainingHourly.PaidThrough = t0.Add(4 * time.Minute)
	v := view(r1, r2, uncat, stopped, earlyHourly, drainingHourly)
	v.Telemetry.Swarms = []fleet.SwarmReport{
		{ID: "s1", BitrateMbps: 5, Relays: []fleet.RelayID{r1.ID}, Viewers: []fleet.PlaceCount{{Place: r1.Place, N: 100}}},
		{ID: "s2", BitrateMbps: 5, Relays: []fleet.RelayID{r1.ID}, Viewers: []fleet.PlaceCount{{Place: r1.Place, N: 10}}},
	}
	c.plan = &plan{
		flows: map[fleet.SwarmID]map[geo.City]float64{
			"s1": {r1.Place.Hub: 700},
			"s2": {r1.Place.Hub: 50},
		},
		keep: map[fleet.RelayID]bool{
			r1.ID: true, r2.ID: true, earlyHourly.ID: false, drainingHourly.ID: false,
		},
		viewers: map[fleet.SwarmID]float64{"s1": 100, "s2": 10},
	}
	d := c.apply(t0, v)
	if !slices.Equal(d.Swarms["s1"], []fleet.RelayID{r1.ID}) {
		t.Errorf("s1 on %v, want [r1]", d.Swarms["s1"])
	}
	if !slices.Equal(d.Swarms["s2"], []fleet.RelayID{r2.ID}) {
		t.Errorf("s2 on %v, want [r2] (not pinned to full r1)", d.Swarms["s2"])
	}
	if !d.Keep[uncat.ID] || !d.Routed[uncat.ID] {
		t.Errorf("uncataloged relay keep=%v routed=%v, want true/true", d.Keep[uncat.ID], d.Routed[uncat.ID])
	}
	if d.Keep[stopped.ID] {
		t.Errorf("stopped relay kept")
	}
	if !d.Keep[earlyHourly.ID] || !d.Routed[earlyHourly.ID] {
		t.Errorf("early hourly keep=%v routed=%v, want kept and routed until drain window", d.Keep[earlyHourly.ID], d.Routed[earlyHourly.ID])
	}
	if !d.Keep[drainingHourly.ID] || d.Routed[drainingHourly.ID] {
		t.Errorf("draining hourly keep=%v routed=%v, want kept and unrouted", d.Keep[drainingHourly.ID], d.Routed[drainingHourly.ID])
	}
}

// meters sells a 1000 Mbps plan at $0.1 an hour, its egress pooled on the
// account, each node adding mbps of allowance over a Month, at $0.01 a GB
// past it.
func meters(mbps float64) *market {
	m := sells("metered", 1000, cloud.Term{Name: "hourly", Rate: usd(0.1), Increment: time.Hour, Commitment: time.Hour})
	m.traffic = cloud.Traffic{Metered: true, Pool: cloud.PoolAccount, Included: uint64(mbps * 1e6 / 8 * cloud.Month.Seconds()), OveragePerGB: usd(0.01)}
	return m
}

// TestTrafficPricedAtExpectedEgress: a swarm needing 500 Mbps draws 300
// Mbps without Headroom. A metered node whose allowance takes 400 Mbps
// carries most of it free, so it costs less than an unmetered one at $0.4
// an hour. With 200 Mbps its overage costs more, and a second node's
// allowance, bought for itself, earns nothing.
func TestTrafficPricedAtExpectedEgress(t *testing.T) {
	for _, tc := range []struct {
		allowance float64
		want      []string
	}{{400, []string{"metered"}}, {200, []string{"free"}}} {
		c := New()
		if err := c.solver(); err != nil {
			t.Skip(err)
		}
		e := newEnv(t0, sells("free", 1000, cloud.Term{Name: "hourly", Rate: usd(0.4), Increment: time.Hour, Commitment: time.Hour}), meters(tc.allowance))
		e.tel.Swarms = []fleet.SwarmReport{{ID: "s", BitrateMbps: 5, Viewers: []fleet.PlaceCount{{Place: geo.At(geo.London), N: 100}}}}
		p, err := c.solve(context.Background(), e, c.viewOf(t, e))
		if err != nil {
			t.Fatal(err)
		}
		var got []string
		for _, b := range p.buys {
			got = append(got, b.Account)
		}
		if !slices.Equal(got, tc.want) {
			t.Errorf("allowance %v Mbps: bought %v, want %v", tc.allowance, got, tc.want)
		}
	}
}

// TestPoolAllowanceTakesEgressOff: a pool's own allowance, whatever its
// nodes, carries the swarm's 300 Mbps of expected egress free up to its
// rate. At 400 Mbps the metered node costs least; at 100 Mbps its overage
// on the other 200 costs more than the unmetered one.
func TestPoolAllowanceTakesEgressOff(t *testing.T) {
	for _, tc := range []struct {
		free float64
		want []string
	}{{400, []string{"metered"}}, {100, []string{"free"}}} {
		c := New()
		if err := c.solver(); err != nil {
			t.Skip(err)
		}
		pooled := meters(0)
		pooled.traffic.PoolIncluded = uint64(tc.free * 1e6 / 8 * cloud.Month.Seconds())
		e := newEnv(t0, sells("free", 1000, cloud.Term{Name: "hourly", Rate: usd(0.4), Increment: time.Hour, Commitment: time.Hour}), pooled)
		e.tel.Swarms = []fleet.SwarmReport{{ID: "s", BitrateMbps: 5, Viewers: []fleet.PlaceCount{{Place: geo.At(geo.London), N: 100}}}}
		p, err := c.solve(context.Background(), e, c.viewOf(t, e))
		if err != nil {
			t.Fatal(err)
		}
		var got []string
		for _, b := range p.buys {
			got = append(got, b.Account)
		}
		if !slices.Equal(got, tc.want) {
			t.Errorf("pool allowance %v Mbps: bought %v, want %v", tc.free, got, tc.want)
		}
	}
}

// TestApplyFillsCheapTrafficFirst puts a swarm on the hub's unmetered relay
// over a metered one with more room.
func TestApplyFillsCheapTrafficFirst(t *testing.T) {
	c := New()
	e := newEnv(t0, sells("free", 500, hourly), meters(0))
	for _, a := range []string{"free", "metered"} {
		e.tel.Relays = append(e.tel.Relays, fleet.RelayReport{
			ID: fleet.RelayID{Account: a, Node: "n"}, Location: "l", Plan: a, State: cloud.StateRunning, Serving: true,
			CreatedAt: t0, PaidThrough: t0.Add(time.Hour),
		})
	}
	e.tel.Swarms = []fleet.SwarmReport{{ID: "s", BitrateMbps: 5, Viewers: []fleet.PlaceCount{{Place: geo.At(geo.London), N: 100}}}}
	v := c.viewOf(t, e)
	keep := map[fleet.RelayID]bool{}
	for id := range v.Relays {
		keep[id] = true
	}
	c.plan = &plan{flows: map[fleet.SwarmID]map[geo.City]float64{"s": {geo.London: 300}}, keep: keep, viewers: map[fleet.SwarmID]float64{"s": 100}}
	d := c.apply(t0, v)
	if got, want := d.Swarms["s"], []fleet.RelayID{{Account: "free", Node: "n"}}; !slices.Equal(got, want) {
		t.Errorf("s on %v, want %v", got, want)
	}
}

// TestSolveBuysWithinQuota: a swarm needs two nodes' capacity. A cheap
// offer's quota has room for one more node, so the solve buys one and keeps
// the dear relay whose paid hour ends, not two that can't both be ordered.
func TestSolveBuysWithinQuota(t *testing.T) {
	c := New()
	if err := c.solver(); err != nil {
		t.Skip(err)
	}
	c.Floor = []string{"europe"}
	cheap := sells("cheap", 1000, cloud.Term{Name: "hourly", Rate: usd(0.05), Increment: time.Hour, Commitment: time.Hour})
	cheap.quotas = []cloud.Quota{{Resource: cloud.ResourceInstances, Limit: 1}}
	e := newEnv(t0, sells("dear", 1000, cloud.Term{Name: "hourly", Rate: usd(2), Increment: time.Hour, Commitment: time.Hour}), cheap)
	dear := fleet.RelayID{Account: "dear", Node: "n1"}
	e.tel.Relays = []fleet.RelayReport{{
		ID: dear, Location: "l", Plan: "dear", Term: "hourly", State: cloud.StateRunning, Serving: true,
		CreatedAt: t0.Add(-time.Hour), PaidThrough: t0,
	}}
	e.tel.Swarms = []fleet.SwarmReport{{ID: "s", BitrateMbps: 5, Relays: []fleet.RelayID{dear}, Viewers: []fleet.PlaceCount{{Place: geo.At(geo.London), N: 250}}}}
	p, err := c.solve(context.Background(), e, c.viewOf(t, e))
	if err != nil {
		t.Fatal(err)
	}
	if !p.keep[dear] {
		t.Errorf("let the dear relay go")
	}
	if len(p.buys) != 1 || p.buys[0].Account != "cheap" {
		t.Errorf("bought %+v, want one cheap node", p.buys)
	}
}

// at is a serving relay at a hub.
func at(node string, city geo.City) *fleet.RelayView {
	r := relay(node, cloud.StateRunning, true)
	r.Place = geo.At(city)
	return r
}

// TestApplySpillsWhileANodeBoots puts the demand of a hub whose node boots
// on the nearest hubs' relays with room, as many as HubsPerSwarm, keeps it
// on the one it is on, and moves it to the node once it serves; a full hub
// with no node booting keeps its demand.
func TestApplySpillsWhileANodeBoots(t *testing.T) {
	c := New()
	c.HubsPerSwarm = 2
	lon := relay("lon", cloud.StateProvisioning, false)
	lon.Place = geo.At(geo.London)
	ams, fra, nyc := at("ams", geo.Amsterdam), at("fra", geo.Frankfurt), at("nyc", geo.NewYork)
	v := view(lon, ams, fra, nyc)
	v.Telemetry.Swarms = []fleet.SwarmReport{{ID: "s", BitrateMbps: 5, Viewers: []fleet.PlaceCount{{Place: geo.At(geo.London), N: 100}}}}
	keep := map[fleet.RelayID]bool{lon.ID: true, ams.ID: true, fra.ID: true, nyc.ID: true}
	for _, tc := range []struct {
		name  string
		mbps  float64
		on    []fleet.RelayID
		serve bool
		want  []fleet.RelayID
	}{
		{"booting", 300, nil, false, []fleet.RelayID{ams.ID}},
		{"past its nearest hubs' room", 2000, nil, false, []fleet.RelayID{ams.ID, fra.ID}},
		{"on a farther hub", 300, []fleet.RelayID{fra.ID}, false, []fleet.RelayID{fra.ID}},
		{"served", 300, []fleet.RelayID{ams.ID}, true, []fleet.RelayID{lon.ID}},
		{"served, past its room", 2000, []fleet.RelayID{lon.ID}, true, []fleet.RelayID{lon.ID}},
	} {
		lon.State, lon.Serving = cloud.StateProvisioning, false
		if tc.serve {
			lon.State, lon.Serving = cloud.StateRunning, true
		}
		v.Telemetry.Swarms[0].Relays = tc.on
		c.plan = &plan{flows: map[fleet.SwarmID]map[geo.City]float64{"s": {geo.London: tc.mbps}}, keep: keep, viewers: map[fleet.SwarmID]float64{"s": 100}}
		if got := c.apply(t0, v).Swarms["s"]; !slices.Equal(got, tc.want) {
			t.Errorf("%s: s on %v, want %v", tc.name, got, tc.want)
		}
	}
}

// TestApplyPlacesNewSwarm puts a swarm new since the plan, with MinViewers
// or more, on the nearest relay with room.
func TestApplyPlacesNewSwarm(t *testing.T) {
	for _, tc := range []struct {
		viewers int
		want    []fleet.RelayID
	}{{10, []fleet.RelayID{{Account: "a", Node: "ams"}}}, {2, nil}} {
		c := New()
		lon, ams, nyc := at("lon", geo.London), at("ams", geo.Amsterdam), at("nyc", geo.NewYork)
		v := view(lon, ams, nyc)
		london := []fleet.PlaceCount{{Place: geo.At(geo.London), N: tc.viewers}}
		v.Telemetry.Swarms = []fleet.SwarmReport{
			{ID: "big", BitrateMbps: 5, Relays: []fleet.RelayID{lon.ID}, Viewers: []fleet.PlaceCount{{Place: geo.At(geo.London), N: 200}}},
			{ID: "new", BitrateMbps: 5, Viewers: london},
		}
		c.plan = &plan{
			flows: map[fleet.SwarmID]map[geo.City]float64{"big": {geo.London: 700}},
			keep:  map[fleet.RelayID]bool{lon.ID: true, ams.ID: true, nyc.ID: true}, viewers: map[fleet.SwarmID]float64{"big": 200},
		}
		d := c.apply(t0, v)
		if got := d.Swarms["new"]; !slices.Equal(got, tc.want) {
			t.Errorf("%d viewers: new on %v, want %v", tc.viewers, got, tc.want)
		}
		if got := d.Swarms["big"]; !slices.Equal(got, []fleet.RelayID{lon.ID}) {
			t.Errorf("%d viewers: big on %v, want [lon]", tc.viewers, got)
		}
	}
}
