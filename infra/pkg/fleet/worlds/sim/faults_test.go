// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim_test

import (
	"strconv"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers"
	"github.com/MemeLabs/strims/infra/pkg/fleet/highs"
	"github.com/MemeLabs/strims/infra/pkg/fleet/worlds/sim"
)

// TestFaults runs two days of the faults scenario, restarting every few
// hours, under each controller: no step error ends the run, no name is
// created twice, no node is deleted within the DNS TTL of its unroute, and
// no record outlives its node by an hour, which would take its unroute
// failing six times running.
func TestFaults(t *testing.T) {
	for _, cn := range controllers.Names() {
		t.Run(cn, func(t *testing.T) {
			t.Parallel()
			if cn == "milp" {
				if _, err := highs.Find(); err != nil {
					t.Skip(err)
				}
			}
			sc := scenario(t, "faults", 2)
			sc.Fleet.RestartEvery = 4 * time.Hour
			dir := t.TempDir()
			r := runNew(t, sc, cn, sim.Options{Seed: 5, Out: dir})
			if r.StepError != "" || r.Restarts < 4 || r.Creates == 0 {
				t.Fatalf("step error %q, %d restarts, %d creates", r.StepError, r.Restarts, r.Creates)
			}
			names(t, dir)
			if r.MaxStray > time.Hour {
				t.Errorf("a record outlived its node by %v", r.MaxStray)
			}
			col, actions := readTable(t, dir, "fleet_actions")
			faults := map[string]int{}
			unrouted := map[string]float64{}
			for _, row := range actions {
				id := row[col["account"]] + "/" + row[col["node"]]
				at, err := strconv.ParseFloat(row[col["t_s"]], 64)
				if err != nil {
					t.Fatal(err)
				}
				faults[row[col["fault"]]]++
				switch row[col["kind"]] {
				case "unroute":
					unrouted[id] = at
				case "delete":
					if u, ok := unrouted[id]; ok && at-u < sc.Fleet.DNSTTL.Seconds() {
						t.Errorf("%s deleted at %.0f s, unrouted at %.0f s", id, at, u)
					}
				}
			}
			if faults["fail"] == 0 || faults["lost"] == 0 || faults["ambiguous"] == 0 {
				t.Errorf("faults drawn %v", faults)
			}
		})
	}
}

// names fails t if a run's nodes share a name.
func names(t *testing.T, dir string) {
	t.Helper()
	col, relays := readTable(t, dir, "fleet_relays")
	seen := map[string]string{}
	for _, row := range relays {
		id, name := row[col["account"]]+"/"+row[col["node"]], row[col["name"]]
		if name == "" {
			continue
		}
		if o, ok := seen[name]; ok {
			t.Errorf("%s and %s are both %q", o, id, name)
		}
		seen[name] = id
	}
}

// TestOutages runs the outages scenario through its API outage and stuck
// creates under each controller: no step error ends the run, no name is
// created twice, and stuck nodes never serve.
func TestOutages(t *testing.T) {
	for _, cn := range controllers.Names() {
		t.Run(cn, func(t *testing.T) {
			t.Parallel()
			if cn == "milp" {
				if _, err := highs.Find(); err != nil {
					t.Skip(err)
				}
			}
			dir := t.TempDir()
			r := runNew(t, scenario(t, "outages", 3), cn, sim.Options{Seed: 5, Out: dir})
			if r.StepError != "" || r.FailedSteps != 0 {
				t.Fatalf("step error %q, %d failed steps", r.StepError, r.FailedSteps)
			}
			names(t, dir)
			col, actions := readTable(t, dir, "fleet_actions")
			stuck := map[string]bool{}
			for _, row := range actions {
				if row[col["kind"]] == "create" && row[col["fault"]] == "outage" && row[col["error"]] == "" {
					stuck[row[col["account"]]+"/"+row[col["node"]]] = true
				}
			}
			rcol, relays := readTable(t, dir, "fleet_relays")
			for _, row := range relays {
				id := row[rcol["account"]] + "/" + row[rcol["node"]]
				if !stuck[id] {
					continue
				}
				if row[rcol["state"]] == "running" {
					t.Errorf("stuck %s ran", id)
				}
				// milp retires a node that never starts at its paid hour.
				if cn == "milp" {
					created, deleted := num(t, row[rcol["created_s"]]), row[rcol["deleted_s"]]
					if deleted == "" || num(t, deleted)-created > 2*3600 {
						t.Errorf("stuck %s, created at %.0f s, deleted at %q", id, created, deleted)
					}
				}
			}
			if cn == "milp" && len(stuck) == 0 {
				t.Error("milp bought nothing in the stuck span")
			}
		})
	}
}

func num(t *testing.T, s string) float64 {
	t.Helper()
	x, err := strconv.ParseFloat(s, 64)
	if err != nil {
		t.Fatal(err)
	}
	return x
}
