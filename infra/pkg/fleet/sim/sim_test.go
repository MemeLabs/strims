// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim_test

import (
	"bytes"
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers/reactive"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers/static"
	"github.com/MemeLabs/strims/infra/pkg/fleet/highs"
	"github.com/MemeLabs/strims/infra/pkg/fleet/sim"
)

func scenario(t *testing.T, name string, days float64) *sim.Scenario {
	sc, err := sim.LoadScenario(name)
	if err != nil {
		t.Fatal(err)
	}
	sc.Demand.Days = min(sc.Demand.Days, days)
	return sc
}

func run(t *testing.T, sc *sim.Scenario, c fleet.Controller, o sim.Options) *sim.Result {
	r, err := sim.Run(context.Background(), sc, c, o)
	if err != nil {
		t.Fatal(err)
	}
	return r
}

func TestBaselinesDay(t *testing.T) {
	for _, c := range []fleet.Controller{static.New(), reactive.New()} {
		r := run(t, scenario(t, "week", 1), c, sim.Options{Seed: 1})
		b, _ := json.Marshal(r)
		t.Logf("%s", b)
		if r.ViewerMinutes == 0 || r.Cost.Total().Amount <= 0 || r.PeakRelays == 0 {
			t.Errorf("result %+v", r)
		}
	}
}

// TestDeterministic runs every scenario's first day twice per controller:
// the tables must be the same bytes.
func TestDeterministic(t *testing.T) {
	for _, name := range sim.Scenarios() {
		for _, cn := range controllers.Builtin() {
			t.Run(name+"/"+cn, func(t *testing.T) {
				t.Parallel()
				if cn == "milp" {
					if _, err := highs.Find(); err != nil {
						t.Skip(err)
					}
				}
				dirs := [2]string{t.TempDir(), t.TempDir()}
				for _, d := range dirs {
					c, _ := controllers.New(cn)
					run(t, scenario(t, name, 1), c, sim.Options{Seed: 7, Out: d})
				}
				es, err := os.ReadDir(dirs[0])
				if err != nil || len(es) == 0 {
					t.Fatalf("tables %v %v", es, err)
				}
				for _, e := range es {
					a, _ := os.ReadFile(filepath.Join(dirs[0], e.Name()))
					b, _ := os.ReadFile(filepath.Join(dirs[1], e.Name()))
					if !bytes.Equal(a, b) {
						t.Errorf("%s differs between runs", e.Name())
					}
				}
			})
		}
	}
}
