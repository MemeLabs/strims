// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package milp

import (
	"cmp"
	"maps"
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
