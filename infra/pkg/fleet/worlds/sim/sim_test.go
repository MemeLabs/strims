// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim_test

import (
	"bytes"
	"context"
	"encoding/csv"
	"encoding/json"
	"errors"
	"io"
	"math"
	"os"
	"path/filepath"
	"strconv"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers/reactive"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers/static"
	"github.com/MemeLabs/strims/infra/pkg/fleet/highs"
	"github.com/MemeLabs/strims/infra/pkg/fleet/worlds/sim"
	"github.com/klauspost/compress/zstd"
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
	r, err := sim.Run(context.Background(), sc, func() fleet.Controller { return c }, o)
	if err != nil {
		t.Fatal(err)
	}
	return r
}

// runNew runs sc under the controller named cn, made anew at each restart.
func runNew(t *testing.T, sc *sim.Scenario, cn string, o sim.Options) *sim.Result {
	t.Helper()
	r, err := sim.Run(context.Background(), sc, func() fleet.Controller {
		c, err := controllers.New(cn)
		if err != nil {
			t.Fatal(err)
		}
		return c
	}, o)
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
		for _, cn := range controllers.Names() {
			t.Run(name+"/"+cn, func(t *testing.T) {
				t.Parallel()
				if cn == "milp" {
					if _, err := highs.Find(); err != nil {
						t.Skip(err)
					}
				}
				dirs := [2]string{t.TempDir(), t.TempDir()}
				for _, d := range dirs {
					runNew(t, scenario(t, name, 1), cn, sim.Options{Seed: 7, Out: d})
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

// readTable reads a run's table, plain or zstd, as its header and rows.
func readTable(t *testing.T, dir, name string) (map[string]int, [][]string) {
	t.Helper()
	var rd io.Reader
	f, err := os.Open(filepath.Join(dir, name+".csv"))
	if errors.Is(err, os.ErrNotExist) {
		f, err = os.Open(filepath.Join(dir, name+".csv.zst"))
		if err == nil {
			z, zerr := zstd.NewReader(f)
			if zerr != nil {
				t.Fatal(zerr)
			}
			defer z.Close()
			rd = z
		}
	} else {
		rd = f
	}
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	rows, err := csv.NewReader(rd).ReadAll()
	if err != nil || len(rows) == 0 {
		t.Fatalf("%s: %v", name, err)
	}
	col := map[string]int{}
	for i, n := range rows[0] {
		col[n] = i
	}
	return col, rows[1:]
}

// TestTablesKeepCounts holds a run's tables to its row's counts: each
// relay's end, each action in order, and the bad minutes by cause.
func TestTablesKeepCounts(t *testing.T) {
	dir := t.TempDir()
	r := run(t, scenario(t, "failures", 1), reactive.New(), sim.Options{Seed: 3, Out: dir})
	if r.Deletes == 0 || r.Failures == 0 {
		t.Fatalf("no deletes or failures to check: %+v", r)
	}
	col, relays := readTable(t, dir, "fleet_relays")
	var deleted, failed int
	for _, row := range relays {
		if row[col["deleted_s"]] != "" {
			deleted++
		}
		if row[col["failed_s"]] != "" {
			failed++
		}
	}
	if deleted != r.Deletes || failed != r.Failures {
		t.Errorf("relays deleted %d failed %d, row %d %d", deleted, failed, r.Deletes, r.Failures)
	}
	col, actions := readTable(t, dir, "fleet_actions")
	creates := 0
	for i, row := range actions {
		if row[col["seq"]] != strconv.Itoa(i) {
			t.Fatalf("action %d has seq %s", i, row[col["seq"]])
		}
		if row[col["kind"]] == "create" {
			creates++
		}
	}
	if creates != r.Creates+r.CreateErrors {
		t.Errorf("%d creates, row %d and %d refused", creates, r.Creates, r.CreateErrors)
	}
	col, swarms := readTable(t, dir, "fleet_swarm_ticks")
	var bad sim.Bad
	for _, row := range swarms {
		for _, c := range []struct {
			name string
			to   *float64
		}{{"shortfall_minutes", &bad.Shortfall}, {"stall_minutes", &bad.Stall}, {"startup_minutes", &bad.Startup},
			{"outage_minutes", &bad.Outage}, {"churn_minutes", &bad.Churn}, {"stranded_minutes", &bad.Stranded}} {
			x, err := strconv.ParseFloat(row[col[c.name]], 64)
			if err != nil {
				t.Fatal(err)
			}
			*c.to += x
		}
	}
	if math.Abs(bad.Total()-r.BadMinutes) > 1e-6*max(1, r.BadMinutes) || math.Abs(bad.Churn-r.Bad.Churn) > 1e-6*max(1, r.Bad.Churn) {
		t.Errorf("swarm ticks' bad minutes %+v, row %+v", bad, r.Bad)
	}
}
