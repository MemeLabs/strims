// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim_test

import (
	"fmt"
	"strings"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/demand"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
	"github.com/MemeLabs/strims/infra/pkg/fleet/worlds/sim"
)

func TestMarket(t *testing.T) {
	sc, err := sim.ParseScenario([]byte(base[:len(base)-len("market: {accounts: [hetzner]}\n")] + `
market:
  accounts: [hetzner, ovh_ca]
  outages: [{account: hetzner, location: nbg1, from: 0s, to: 1h}]
fleet: {boot: 2m}
`))
	if err != nil {
		t.Fatal(err)
	}
	dir := t.TempDir()
	var states []cloud.State
	var serving []bool
	run(t, sc, &script{do: func(env fleet.Env, d *fleet.Desired, step int) {
		if step == 0 {
			d.Buys = append(d.Buys, fleet.Buy{Account: "hetzner", Spec: cloud.NodeSpec{Name: "a", Location: "nbg1", Plan: "cx23"}},
				fleet.Buy{Account: "hetzner", Spec: cloud.NodeSpec{Name: "b", Location: "fsn1", Plan: "cx23"}})
			for i := range 9 {
				d.Buys = append(d.Buys, fleet.Buy{Account: "ovh_ca", Spec: cloud.NodeSpec{Name: fmt.Sprint("o", i), Location: "GRA11", Plan: "b2-7"}})
			}
		}
		state, on := cloud.State("gone"), false
		for _, r := range env.Telemetry().Relays {
			if r.Name == "b" {
				state, on = r.State, r.Serving
				if step >= 30 {
					delete(d.Keep, r.ID)
				}
			}
		}
		states, serving = append(states, state), append(serving, on)
	}}, sim.Options{Seed: 3, Out: dir, Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.London, 1, 60)})

	col, actions := readTable(t, dir, "fleet_actions")
	errs := map[string][]string{}
	for _, row := range actions {
		if row[col["kind"]] == "create" {
			errs[row[col["detail"]]] = append(errs[row[col["detail"]]], row[col["error"]])
		}
	}
	quota := errs["b2-7@GRA11"]
	if len(errs["cx23@nbg1"]) != 1 || !strings.Contains(errs["cx23@nbg1"][0], "sold out") || len(errs["cx23@fsn1"]) != 1 || errs["cx23@fsn1"][0] != "" ||
		len(quota) == 0 || !strings.Contains(quota[len(quota)-1], "quota") || quota[0] != "" {
		t.Errorf("creates %v", errs)
	}
	// Bought at step 0, b shows from step 1. Left out of Keep at step 30, it
	// is deleted then, as it never served routed, and gone a delete time
	// after.
	if states[0] != "gone" || states[1] != cloud.StateProvisioning || states[29] != cloud.StateRunning || states[31] != cloud.StateDeleting || states[33] != "gone" {
		t.Errorf("states %v", states)
	}
	first := -1
	for i, s := range serving {
		if s && first < 0 {
			first = i
		}
	}
	if first < 2 || first > 15 {
		t.Errorf("serving from step %d: %v", first, serving)
	}
}

func TestOracle(t *testing.T) {
	sc := unit(t, "")
	var seen []int
	run(t, sc, &script{do: func(env fleet.Env, _ *fleet.Desired, _ int) {
		if o := env.Oracle(); o != nil {
			n := 0
			if v, ok := o.Viewers(env.Now().Add(10 * time.Minute))["s0"]; ok {
				n = v[geo.Tokyo]
			}
			seen = append(seen, n)
		}
	}}, sim.Options{Oracle: true, Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.Tokyo, 7, 30)})
	if len(seen) == 0 || seen[0] != 7 || seen[25] != 0 {
		t.Errorf("oracle saw %v", seen)
	}
	run(t, sc, &script{do: func(env fleet.Env, _ *fleet.Desired, _ int) {
		if env.Oracle() != nil {
			t.Error("a scored run has an oracle")
		}
	}}, sim.Options{Trace: oneStream(demand.HomeSeed, 20, 4.5, geo.Tokyo, 7, 3)})
}
