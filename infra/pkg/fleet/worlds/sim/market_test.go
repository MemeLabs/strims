// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim_test

import (
	"context"
	"fmt"
	"math"
	"strconv"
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

// TestCancelRunsOut: a VPS cancelled within its notice serves, Deleting,
// until its paid month ends and is billed that month; one cancelled past
// its notice runs into a second month.
func TestCancelRunsOut(t *testing.T) {
	sc, err := sim.ParseScenario([]byte(base[:len(base)-len("market: {accounts: [hetzner]}\n")] + "market: {accounts: [ovh_ca_vps]}\n"))
	if err != nil {
		t.Fatal(err)
	}
	start := time.Date(2027, 1, 4, 0, 0, 0, 0, time.UTC)
	tr := &demand.Trace{Start: start, Tick: time.Hour, Steps: make([]demand.Step, 801)}
	dir := t.TempDir()
	type seen struct {
		state   cloud.State
		serving bool
		paid    time.Time
	}
	at := map[string][]seen{"v": nil, "w": nil}
	run(t, sc, &script{do: func(env fleet.Env, d *fleet.Desired, step int) {
		if step == 0 {
			for _, name := range []string{"v", "w"} {
				d.Buys = append(d.Buys, fleet.Buy{Account: "ovh_ca_vps", Spec: cloud.NodeSpec{Name: name, Location: "BHS", Plan: "vps-2027-model1"}})
			}
		}
		got := map[string]seen{}
		for _, r := range env.Telemetry().Relays {
			got[r.Name] = seen{r.State, r.Serving, r.PaidThrough}
			if r.Name == "v" && step >= 24 || r.Name == "w" && step >= 718 {
				d.Cancel[r.ID] = true
			}
		}
		for name := range at {
			at[name] = append(at[name], got[name])
		}
	}}, sim.Options{Seed: 1, Out: dir, Trace: tr})

	month := start.Add(cloud.Month)
	for name, steps := range at {
		for k, s := range steps {
			end, cancel := month, 24
			if name == "w" {
				end, cancel = month.Add(cloud.Month), 718
			}
			// The reports show a change a tick or two after it.
			now, last := start.Add(time.Duration(k)*time.Hour), int(end.Sub(start)/time.Hour)
			switch {
			case k < 2 || k > cancel && k <= cancel+2 || k >= last && k <= last+2:
			case k <= cancel:
				if s.state != cloud.StateRunning || !s.paid.Equal(month) {
					t.Fatalf("%s at %d: %+v before its cancel", name, k, s)
				}
			case now.Before(end):
				if s.state != cloud.StateDeleting || !s.serving || !s.paid.Equal(end) {
					t.Fatalf("%s at %d: %+v cancelled, want Deleting and serving to %s", name, k, s, end)
				}
			case s.serving || s.state != "":
				t.Fatalf("%s at %d: %+v past its end %s", name, k, s, end)
			}
		}
	}
	col, rows := readTable(t, dir, "fleet_relays")
	for _, row := range rows {
		if row[col["name"]] == "v" && row[col["cost"]] != "5.3500000000000005" {
			t.Errorf("v cost %s, want a month's 5.35", row[col["cost"]])
		}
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

// TestUsageReportsTheBill: an account reports a node pool per Hetzner node,
// its allowance accrued so far and its egress, as the node's.
func TestUsageReportsTheBill(t *testing.T) {
	sc := unit(t, "initial: [{account: hetzner, location: fsn1, plan: cx23, routed: true}]\n")
	var u *cloud.Usage
	var included uint64
	var at time.Duration
	run(t, sc, &script{do: func(env fleet.Env, d *fleet.Desired, step int) {
		assignAll(env, d, step)
		if step != 50 {
			return
		}
		a := env.Accounts().List[0]
		var err error
		if u, err = a.Usage(context.Background()); err != nil {
			t.Fatal(err)
		}
		cat, _ := a.Catalog(context.Background())
		for _, o := range cat.Offers {
			if o.Plan == "cx23" && o.Location == "fsn1" {
				included = o.Traffic.Included
			}
		}
		at = env.Now().Sub(time.Date(2027, 1, 4, 0, 0, 0, 0, time.UTC))
	}}, sim.Options{Trace: oneStream(demand.CloudIngress, 0, 4.5, geo.London, 50, 60)})
	if u == nil || len(u.Pools) != 1 || len(u.Nodes) != 1 {
		t.Fatalf("usage %+v", u)
	}
	p, n := u.Pools[0], u.Nodes[0]
	if p.Scope != cloud.PoolNode || p.Node != n.Node || p.Used != n.EgressBytes || n.EgressBytes == 0 {
		t.Errorf("pool %+v, node %+v: want the node's own pool, its egress used", p, n)
	}
	if want := float64(included) * float64(at) / float64(cloud.Month); math.Abs(float64(p.Included)-want) > 1 {
		t.Errorf("included %d, want %.0f accrued over %v", p.Included, want, at)
	}
}

// TestRelayHours: a routed relay's rows cover each hour it lived, routed
// its whole hours, and its hours' egress is the fleet's egress at its
// ticks, as billed.
func TestRelayHours(t *testing.T) {
	sc := unit(t, "initial: [{account: hetzner, location: fsn1, plan: cx23, routed: true}]\n")
	dir := t.TempDir()
	run(t, sc, &script{do: assignAll}, sim.Options{Out: dir, Trace: oneStream(demand.CloudIngress, 0, 4.5, geo.London, 50, 90)})
	tc, ticks := readTable(t, dir, "fleet_ticks")
	var fleet float64
	for _, r := range ticks {
		mbps, _ := strconv.ParseFloat(r[tc["egress_mbps"]], 64)
		fleet += mbps * 1e6 / 8 * 60
	}
	hc, hours := readTable(t, dir, "fleet_relay_hours")
	if len(hours) != 2 {
		t.Fatalf("rows %v, want hours 0 and 1 of the one node", hours)
	}
	var egress float64
	for i, r := range hours {
		egressBytes, _ := strconv.ParseFloat(r[hc["egress_bytes"]], 64)
		routed, _ := strconv.ParseFloat(r[hc["routed_s"]], 64)
		egress += egressBytes
		// Ticks 0-59 fall in hour 0 and ticks 60-90 in hour 1.
		if want := []float64{3600, 31 * 60}[i]; r[hc["hour"]] != strconv.Itoa(i) || routed != want {
			t.Errorf("row %v: want hour %d routed %v s", r, i, want)
		}
	}
	if egress == 0 || math.Abs(egress-fleet) > float64(len(ticks)) {
		t.Errorf("egress %.0f bytes, fleet's %.0f", egress, fleet)
	}
}
