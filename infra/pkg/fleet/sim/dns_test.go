// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim_test

import (
	"strconv"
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
