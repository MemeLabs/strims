// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim_test

import (
	"context"
	"fmt"
	"math"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/demand"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
	"github.com/MemeLabs/strims/infra/pkg/fleet/worlds/sim"
)

const base = `
name: unit
price: 0.01
demand: {start: 2027-01-04T00:00:00Z, days: 1, tick: 1m, viewers: {session_minutes: {median: 25}}}
market: {accounts: [hetzner]}
`

func unit(t *testing.T, initial string) *sim.Scenario {
	sc, err := sim.ParseScenario([]byte(base + initial))
	if err != nil {
		t.Fatal(err)
	}
	return sc
}

// oneStream is a trace of a stream from London watched by n viewers in c
// for ticks.
func oneStream(in demand.Ingress, seedUp, bitrate float64, c geo.City, n, ticks int) *demand.Trace {
	return streamFrom(geo.London, in, seedUp, bitrate, c, n, ticks)
}

func streamFrom(home geo.City, in demand.Ingress, seedUp, bitrate float64, c geo.City, n, ticks int) *demand.Trace {
	tr := &demand.Trace{
		Start: time.Date(2027, 1, 4, 0, 0, 0, 0, time.UTC), Tick: time.Minute,
		Streams: []demand.Stream{{ID: 0, Home: home, Ingress: in, SeedUpMbps: seedUp, BitrateMbps: bitrate, Start: 0, End: ticks}},
		Steps:   make([]demand.Step, ticks+1),
	}
	co := demand.Cohort{Stream: 0, City: c, Class: demand.Class{Access: geo.Cable, Client: demand.Browser}}
	tr.Steps[0].Joins = []demand.Count{{Cohort: co, N: n}}
	tr.Steps[ticks].Leaves = []demand.Count{{Cohort: co, N: n}}
	return tr
}

// script keeps the fleet as it is and calls do at each step to change it.
type script struct {
	do func(env fleet.Env, d *fleet.Desired, step int)
	n  int
}

func (s *script) Name() string            { return "script" }
func (s *script) Interval() time.Duration { return time.Minute }
func (s *script) Step(_ context.Context, env fleet.Env) (*fleet.Desired, error) {
	d := fleet.NewDesired()
	t := env.Telemetry()
	for _, r := range t.Relays {
		d.Keep[r.ID] = true
		d.Routed[r.ID] = r.Routed
	}
	for _, sw := range t.Swarms {
		if len(sw.Relays) > 0 {
			d.Swarms[sw.ID] = sw.Relays
		}
	}
	if s.do != nil {
		s.do(env, d, s.n)
	}
	s.n++
	return d, nil
}

func near(a, b, tol float64) bool { return math.Abs(a-b) <= tol }

func TestSeedBelowBitrate(t *testing.T) {
	sc := unit(t, "initial: [{account: hetzner, location: fsn1, plan: cx23, routed: true}]\n")
	// A 3 Mbit/s seed uplink, half of it usable, under a 3 Mbit/s stream
	// to one viewer: half the stream arrives.
	r := run(t, sc, &script{}, sim.Options{Trace: oneStream(demand.HomeSeed, 3, 3, geo.London, 1, 30)})
	if near(r.Bad.Shortfall, 0, 1e-9) || r.Bad.Shortfall < 25 {
		t.Errorf("shortfall %v of %v minutes", r.Bad.Shortfall, r.ViewerMinutes)
	}
}

func assignAll(env fleet.Env, d *fleet.Desired, _ int) {
	t := env.Telemetry()
	for _, s := range t.Swarms {
		for _, r := range t.Relays {
			if r.Serving && len(s.Relays) == 0 {
				d.Swarms[s.ID] = append(d.Swarms[s.ID], r.ID)
			}
		}
	}
}

func TestNearRelayServesBetter(t *testing.T) {
	const viewers = 267
	results := map[string]*sim.Result{}
	for _, loc := range []string{"ash", "fsn1"} {
		sc := unit(t, "initial: [{account: hetzner, location: "+loc+", plan: ccx13, routed: true}]\n")
		results[loc] = run(t, sc, &script{do: assignAll}, sim.Options{Trace: streamFrom(geo.NewYork, demand.HomeSeed, 20, 4.5, geo.NewYork, viewers, 60)})
	}
	n, f := results["ash"], results["fsn1"]
	// The swarm reaches the relay two ticks in, past the report delay.
	if n.Bad.Shortfall > 2*viewers {
		t.Errorf("near relay: shortfall %v minutes", n.Bad.Shortfall)
	}
	if n.LagP50 >= f.LagP50 || n.StartupP50 >= f.StartupP50 || n.BadMinutes >= f.BadMinutes {
		t.Errorf("near lag %v startup %v bad %v; far lag %v startup %v bad %v",
			n.LagP50, n.StartupP50, n.BadMinutes, f.LagP50, f.StartupP50, f.BadMinutes)
	}
}

func TestRelayUploadsItsUseAtMost(t *testing.T) {
	for _, use := range []float64{0.6, 0.9} {
		sc := unit(t, fmt.Sprintf("swarm: {relay_use: %g}\ninitial: [{account: hetzner, location: fsn1, plan: cx23, routed: true}]\n", use))
		// Far more viewers on cable than the relay carries.
		r := run(t, sc, &script{do: assignAll}, sim.Options{Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.London, 2000, 60)})
		if r.Utilization > use+1e-9 || r.Utilization < 0.9*use {
			t.Errorf("relay_use %g: utilization %.3f", use, r.Utilization)
		}
	}
}

func TestUnassignCostsARelink(t *testing.T) {
	sc := unit(t, "initial: [{account: hetzner, location: fsn1, plan: cx23, routed: true}]\n")
	keep := run(t, sc, &script{do: assignAll}, sim.Options{Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.London, 40, 60)})
	drop := run(t, sc, &script{do: func(env fleet.Env, d *fleet.Desired, step int) {
		if step < 30 {
			assignAll(env, d, step)
			return
		}
		clear(d.Swarms)
	}}, sim.Options{Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.London, 40, 60)})
	if keep.Bad.Churn != 0 || drop.Bad.Churn <= 0 || drop.Unassigns != 1 {
		t.Errorf("churn kept %v, dropped %v (%d unassigns)", keep.Bad.Churn, drop.Bad.Churn, drop.Unassigns)
	}
	// With a second relay to relink to, losing one costs its viewers the
	// abrupt relink, and unassigning it the graceful one.
	two := "initial: [{account: hetzner, location: fsn1, plan: cx23, routed: true}, {account: hetzner, location: nbg1, plan: cx23, routed: true}]\n"
	left := run(t, unit(t, two), &script{do: func(env fleet.Env, d *fleet.Desired, step int) {
		assignAll(env, d, step)
		if step < 30 {
			return
		}
		for _, r := range env.Telemetry().Relays {
			if r.Location == "fsn1" {
				for id, rs := range d.Swarms {
					d.Swarms[id] = slices.DeleteFunc(slices.Clone(rs), func(x fleet.RelayID) bool { return x == r.ID })
				}
			}
		}
	}}, sim.Options{Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.London, 3560, 60)})
	dark, err := sim.ParseScenario([]byte(strings.Replace(base, "market: {accounts: [hetzner]}",
		"market: {accounts: [hetzner], outages: [{kind: blackout, account: hetzner, location: fsn1, from: 30m, to: 2h}]}", 1) + two))
	if err != nil {
		t.Fatal(err)
	}
	lost := run(t, dark, &script{do: assignAll}, sim.Options{Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.London, 3560, 60)})
	want := sc.Swarm.ReconnectAbrupt.Seconds() / sc.Swarm.Reconnect.Seconds()
	if got := lost.Bad.Churn / left.Bad.Churn; left.Bad.Churn <= 0 || !near(got, want, 0.05*want) {
		t.Errorf("churn lost %.2f, left %.2f: %.3f, want %.3f", lost.Bad.Churn, left.Bad.Churn, got, want)
	}
}

func TestCloudPushNeedsARelay(t *testing.T) {
	sc := unit(t, "")
	r := run(t, sc, &script{}, sim.Options{Trace: oneStream(demand.CloudIngress, 0, 4.5, geo.London, 5, 20)})
	if r.Bad.Stranded < 99 {
		t.Errorf("no relay: %+v", r.Bad)
	}
	sc = unit(t, "initial: [{account: hetzner, location: fsn1, plan: cx23, routed: true}]\n")
	r = run(t, sc, &script{}, sim.Options{Trace: oneStream(demand.CloudIngress, 0, 4.5, geo.London, 5, 20)})
	if r.Bad.Outage > 5 || r.Bad.Shortfall > 0 {
		t.Errorf("a relay: %+v", r.Bad)
	}
}
