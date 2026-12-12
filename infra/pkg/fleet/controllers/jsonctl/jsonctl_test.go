// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package jsonctl_test

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/controllers/jsonctl"
	"github.com/MemeLabs/strims/infra/pkg/fleet/sim"
)

// TestMain runs the test binary as a controller process when asked.
func TestMain(m *testing.M) {
	if os.Getenv("FLEET_JSONCTL_HELPER") == "1" {
		helper()
		os.Exit(0)
	}
	os.Exit(m.Run())
}

// helper buys the cheapest offer per Mbps in three regions, routes what
// serves and puts swarms of five viewers or more on a relay with room.
func helper() {
	in := bufio.NewScanner(os.Stdin)
	in.Buffer(make([]byte, 1<<20), 64<<20)
	out := json.NewEncoder(os.Stdout)
	var hello jsonctl.Hello
	if !in.Scan() || json.Unmarshal(in.Bytes(), &hello) != nil {
		os.Exit(2)
	}
	bought := false
	for in.Scan() {
		var o jsonctl.Observation
		if err := json.Unmarshal(in.Bytes(), &o); err != nil {
			os.Exit(3)
		}
		var r jsonctl.Reply
		if !bought {
			bought = true
			best := map[string]*fleet.Offering{}
			for _, i := range o.Orderable {
				of := hello.Offerings[i]
				region := of.Place.Hub.Region()
				if of.CapacityMbps >= 150 && (best[region] == nil || of.PerMbps < best[region].PerMbps) {
					best[region] = of
				}
			}
			for k, region := range []string{"north-america", "europe", "asia"} {
				if of := best[region]; of != nil {
					r.Actions = append(r.Actions, jsonctl.Action{Op: "create", Account: of.Account, Location: of.Offer.Location,
						Plan: of.Plan.ID, Name: fmt.Sprintf("helper-%d", k)})
				}
			}
		}
		load := map[fleet.RelayID]int{}
		var serving []fleet.RelayID
		for _, rr := range o.Telemetry.Relays {
			if rr.Serving {
				serving = append(serving, rr.ID)
				load[rr.ID] = len(rr.Swarms)
				if !rr.Routed {
					r.Actions = append(r.Actions, jsonctl.Action{Op: "route", Account: rr.ID.Account, Node: rr.ID.Node})
				}
			}
		}
		for _, s := range o.Telemetry.Swarms {
			if s.ViewerCount() < 5 || len(s.Relays) > 0 {
				continue
			}
			for _, id := range serving {
				if load[id] < hello.MaxSwarms {
					load[id]++
					r.Actions = append(r.Actions, jsonctl.Action{Op: "assign", Account: id.Account, Node: id.Node, Swarm: s.ID})
					break
				}
			}
		}
		if err := out.Encode(r); err != nil {
			os.Exit(4)
		}
	}
}

func TestProcess(t *testing.T) {
	t.Setenv("FLEET_JSONCTL_HELPER", "1")
	sc, err := sim.LoadScenario("week")
	if err != nil {
		t.Fatal(err)
	}
	sc.Demand.Days = 0.25
	dirs := [2]string{t.TempDir(), t.TempDir()}
	var rs [2]*sim.Result
	for i, d := range dirs {
		c := jsonctl.New()
		c.Command = os.Args[0]
		rs[i], err = sim.Run(context.Background(), sc, c, sim.Options{Seed: 3, Out: d})
		if err != nil {
			t.Fatal(err)
		}
	}
	r := rs[0]
	if r.Creates != 3 || r.Assigns == 0 || r.ViewerMinutes == 0 || r.BadMinutes >= r.ViewerMinutes {
		t.Errorf("result %+v", r)
	}
	es, _ := os.ReadDir(dirs[0])
	for _, e := range es {
		a, _ := os.ReadFile(filepath.Join(dirs[0], e.Name()))
		b, _ := os.ReadFile(filepath.Join(dirs[1], e.Name()))
		if !bytes.Equal(a, b) {
			t.Errorf("%s differs between runs", e.Name())
		}
	}
}
