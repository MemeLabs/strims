// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim_test

import (
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/demand"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
	"github.com/MemeLabs/strims/infra/pkg/fleet/sim"
)

// TestRecordsOutliveTheirNodes deletes a routed relay that stopped serving
// while every unroute is lost: its record stays a stray, which the reports
// list and the reconciler unroutes again at each deadline.
func TestRecordsOutliveTheirNodes(t *testing.T) {
	sc, err := sim.ParseScenario([]byte(`
name: unit
price: 0.01
demand: {start: 2027-01-04T00:00:00Z, days: 1, tick: 1m, viewers: {session_minutes: {median: 25}}}
market:
  accounts: [hetzner]
  outages: [{kind: blackout, account: hetzner, location: fsn1, from: 5m, to: 2h}]
actions: {route: {lost: 1}}
initial:
  - {account: hetzner, location: fsn1, plan: cx23, routed: true}
  - {account: hetzner, location: nbg1, plan: cx23, routed: true}
`))
	if err != nil {
		t.Fatal(err)
	}
	var gone fleet.RelayID
	shown := 0
	drop := &script{do: func(env fleet.Env, d *fleet.Desired, step int) {
		for _, id := range env.Telemetry().Strays {
			if id != gone {
				t.Errorf("step %d: stray %v", step, id)
			}
			shown++
		}
		for _, r := range env.Telemetry().Relays {
			if r.Location == "fsn1" && step >= 10 {
				gone = r.ID
				delete(d.Keep, r.ID)
			}
		}
	}}
	dir := t.TempDir()
	r := run(t, sc, drop, sim.Options{Out: dir, Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.London, 5, 60)})
	if r.Deletes != 1 || r.MaxStray < 40*time.Minute || shown == 0 {
		t.Errorf("%d deletes, the longest stray %v, shown %d times", r.Deletes, r.MaxStray, shown)
	}
	col, ticks := readTable(t, dir, "fleet_ticks")
	last := ticks[len(ticks)-1]
	if last[col["relays_stray"]] != "1" || last[col["relays_routed"]] != "1" {
		t.Errorf("the last tick: %s stray, %s routed", last[col["relays_stray"]], last[col["relays_routed"]])
	}
	col, actions := readTable(t, dir, "fleet_actions")
	var unroutes []float64
	for _, row := range actions {
		if row[col["kind"]] == "unroute" {
			at, err := strconv.ParseFloat(row[col["t_s"]], 64)
			if err != nil {
				t.Fatal(err)
			}
			unroutes = append(unroutes, at)
		}
	}
	// The first unroute comes with the delete; the rest, of the stray, a
	// deadline apart.
	if len(unroutes) < 8 {
		t.Fatalf("unroutes at %v", unroutes)
	}
	for i := 2; i < len(unroutes); i++ {
		if gap := unroutes[i] - unroutes[i-1]; gap < 5*60 || gap > 7*60 {
			t.Errorf("unroutes at %v", unroutes)
			break
		}
	}
}

// dnsUnit is the unit scenario with its market's outages and initial
// fleet given.
func dnsUnit(t *testing.T, outages, initial string) *sim.Scenario {
	t.Helper()
	sc, err := sim.ParseScenario([]byte(`
name: unit
price: 0.01
demand: {start: 2027-01-04T00:00:00Z, days: 1, tick: 1m, viewers: {session_minutes: {median: 25}}}
market: {accounts: [hetzner], outages: [` + outages + `]}
initial: [` + initial + `]
`))
	if err != nil {
		t.Fatal(err)
	}
	return sc
}

// joinsAt is a stream from London watched by n viewers there joining at
// each of ticks, all leaving at the end.
func joinsAt(n, end int, ticks ...int) *demand.Trace {
	tr := oneStream(demand.HomeSeed, 20, 4.5, geo.London, 0, end)
	co := demand.Cohort{Stream: 0, City: geo.London, Class: demand.Class{Access: geo.Cable, Client: demand.Browser}}
	tr.Steps[0].Joins, tr.Steps[end].Leaves = nil, []demand.Count{{Cohort: co, N: n * len(ticks)}}
	for _, k := range ticks {
		tr.Steps[k].Joins = append(tr.Steps[k].Joins, demand.Count{Cohort: co, N: n})
	}
	return tr
}

// viewers runs sc and gives, at each step, the viewers each relay
// bootstrapped by its location and plan, as the reports showed them.
func viewers(t *testing.T, sc *sim.Scenario, tr *demand.Trace, routed func(fleet.RelayReport) bool) ([]map[string]int, *sim.Result) {
	t.Helper()
	var at []map[string]int
	c := &script{do: func(env fleet.Env, d *fleet.Desired, _ int) {
		name := map[fleet.RelayID]string{}
		for _, r := range env.Telemetry().Relays {
			name[r.ID] = r.Location + "/" + r.Plan
			if routed != nil {
				d.Routed[r.ID] = routed(r)
			}
		}
		by := map[string]int{}
		for _, sw := range env.Telemetry().Swarms {
			for _, v := range sw.Viewers {
				by[name[v.Relay]] += v.N
			}
		}
		at = append(at, by)
	}}
	return at, run(t, sc, c, sim.Options{Trace: tr})
}

// TestNearestLocationAnswers splits London's viewers over Falkenstein's
// two relays, one location, and gives Ashburn's none.
func TestNearestLocationAnswers(t *testing.T) {
	sc := dnsUnit(t, "", `{account: hetzner, location: fsn1, plan: cx23, routed: true},
		{account: hetzner, location: fsn1, plan: ccx13, routed: true}, {account: hetzner, location: ash, plan: ccx13, routed: true}`)
	at, _ := viewers(t, sc, joinsAt(41, 10, 0), nil)
	got := at[len(at)-1]
	if got["fsn1/cx23"]+got["fsn1/ccx13"] != 41 || min(got["fsn1/cx23"], got["fsn1/ccx13"]) != 20 || got["ash/ccx13"] != 0 {
		t.Errorf("viewers by relay %v", got)
	}
}

// TestAnAnchorAnswersItsLocations splits London's viewers over the relays
// at Falkenstein and Nuremberg, one anchor's locations.
func TestAnAnchorAnswersItsLocations(t *testing.T) {
	sc := dnsUnit(t, "", `{account: hetzner, location: fsn1, plan: cx23, routed: true}, {account: hetzner, location: nbg1, plan: cx23, routed: true}`)
	at, _ := viewers(t, sc, joinsAt(41, 10, 0), nil)
	if got := at[len(at)-1]; got["fsn1/cx23"]+got["nbg1/cx23"] != 41 || min(got["fsn1/cx23"], got["nbg1/cx23"]) != 20 {
		t.Errorf("viewers by relay %v", got)
	}
}

// TestEightOfNine answers eight of a location's nine relays, the eight
// rotating each TTL.
func TestEightOfNine(t *testing.T) {
	var initial []string
	for range 9 {
		initial = append(initial, "{account: hetzner, location: fsn1, plan: cx23, routed: true}")
	}
	sc := dnsUnit(t, "", strings.Join(initial, ", "))
	var seen []map[fleet.RelayID]int
	c := &script{do: func(env fleet.Env, _ *fleet.Desired, _ int) {
		by := map[fleet.RelayID]int{}
		for _, sw := range env.Telemetry().Swarms {
			for _, v := range sw.Viewers {
				by[v.Relay] = v.N
			}
		}
		seen = append(seen, by)
	}}
	run(t, sc, c, sim.Options{Trace: joinsAt(80, 10, 0, 2)})
	first := seen[1]
	if len(first) != 8 {
		t.Fatalf("the first joins' relays %v", first)
	}
	for id, n := range first {
		if n != 10 {
			t.Errorf("%v bootstrapped %d of the first 80", id, n)
		}
	}
	if last := seen[len(seen)-1]; len(last) != 9 {
		t.Errorf("the relays after two TTLs' joins %v", last)
	}
}

// TestDeadAddressesCostDials costs a cohort whose answer holds a dead
// address and a live one half a dial timeout, the expected dead addresses
// tried, and puts it all on the live one.
func TestDeadAddressesCostDials(t *testing.T) {
	alone := dnsUnit(t, "", `{account: hetzner, location: fsn1, plan: ccx13, routed: true}, {account: hetzner, location: ash, plan: ccx13, routed: true}`)
	dead := dnsUnit(t, "{kind: blackout, account: hetzner, location: fsn1, plan: cx23, from: 0s, to: 2h}",
		`{account: hetzner, location: fsn1, plan: ccx13, routed: true}, {account: hetzner, location: fsn1, plan: cx23, routed: true}`)
	_, a := viewers(t, alone, joinsAt(10, 10, 0), nil)
	at, d := viewers(t, dead, joinsAt(10, 10, 0), nil)
	if got := at[len(at)-1]; got["fsn1/ccx13"] != 10 {
		t.Errorf("viewers by relay %v", got)
	}
	if !near(d.StartupP50-a.StartupP50, 5, 0.01) {
		t.Errorf("startup %v s beside a dead address, %v s alone", d.StartupP50, a.StartupP50)
	}
}

// TestNoLiveAddressResolvesAnew costs a cohort whose cached answer holds
// only a dead address a dial timeout, after which a fresh answer serves
// it.
func TestNoLiveAddressResolvesAnew(t *testing.T) {
	fresh := dnsUnit(t, "", `{account: hetzner, location: fsn1, plan: cx23}, {account: hetzner, location: ash, plan: ccx13, routed: true}`)
	stale := dnsUnit(t, "{kind: blackout, account: hetzner, location: fsn1, from: 0s, to: 2h}",
		`{account: hetzner, location: fsn1, plan: cx23, routed: true}, {account: hetzner, location: ash, plan: ccx13, routed: true}`)
	serving := func(r fleet.RelayReport) bool { return r.Serving }
	// The unroute lands at tick 2: the step at tick 1 reads tick 0's
	// report.
	_, f := viewers(t, fresh, joinsAt(10, 10, 2), serving)
	at, s := viewers(t, stale, joinsAt(10, 10, 2), serving)
	if got := at[len(at)-1]; got["ash/ccx13"] != 10 {
		t.Errorf("viewers by relay %v", got)
	}
	if !near(s.StartupP50-f.StartupP50, 10, 0.01) || s.Bad.Stranded != 0 {
		t.Errorf("startup %v s after a stale answer, %v s fresh; %v stranded", s.StartupP50, f.StartupP50, s.Bad.Stranded)
	}
}

// TestBlackoutStrandsUntilUnrouted strands London's viewers when
// Falkenstein's relay goes dark, the nearest location's only record, until
// the controller unroutes it and Ashburn answers them.
func TestBlackoutStrandsUntilUnrouted(t *testing.T) {
	sc := dnsUnit(t, "{kind: blackout, account: hetzner, location: fsn1, from: 10m, to: 2h}",
		`{account: hetzner, location: fsn1, plan: cx23, routed: true}, {account: hetzner, location: ash, plan: ccx13, routed: true}`)
	tr := joinsAt(10, 60, 0)
	_, kept := viewers(t, sc, tr, nil)
	at, unrouted := viewers(t, sc, tr, func(r fleet.RelayReport) bool { return r.Serving })
	if kept.Bad.Stranded < 10*45 {
		t.Errorf("kept routed: %v stranded minutes", kept.Bad.Stranded)
	}
	if unrouted.Bad.Stranded <= 0 || unrouted.Bad.Stranded > 10*4 {
		t.Errorf("unrouted: %v stranded minutes", unrouted.Bad.Stranded)
	}
	if got := at[len(at)-1]; got["ash/ccx13"] != 10 {
		t.Errorf("viewers by relay %v", got)
	}
}

// TestBlackedOutPushReconnects moves a push off its relay when the relay
// goes dark, to the next location once the controller unroutes the dark
// one.
func TestBlackedOutPushReconnects(t *testing.T) {
	sc := dnsUnit(t, "{kind: blackout, account: hetzner, location: nbg1, from: 10m, to: 2h}",
		`{account: hetzner, location: nbg1, plan: cx23, routed: true}, {account: hetzner, location: hel1, plan: cx23, routed: true}`)
	tr := oneStream(demand.CloudIngress, 0, 4.5, geo.London, 5, 60)
	var ingress []string
	c := &script{do: func(env fleet.Env, d *fleet.Desired, _ int) {
		loc := map[fleet.RelayID]string{}
		for _, r := range env.Telemetry().Relays {
			loc[r.ID] = r.Location
			d.Routed[r.ID] = r.Serving
		}
		for _, sw := range env.Telemetry().Swarms {
			if sw.Ingress != nil {
				ingress = append(ingress, loc[*sw.Ingress])
			}
		}
	}}
	r := run(t, sc, c, sim.Options{Trace: tr})
	// Its viewers, stranded too until the unroute, count once.
	if lost := r.Bad.Outage + r.Bad.Stranded; r.IngressDrops != 1 || lost <= 0 || lost > 5*5 {
		t.Errorf("%d ingress drops, %v outage and %v stranded minutes", r.IngressDrops, r.Bad.Outage, r.Bad.Stranded)
	}
	if len(ingress) == 0 || ingress[0] != "nbg1" || ingress[len(ingress)-1] != "hel1" {
		t.Errorf("ingress by step %v", ingress)
	}
}
