// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package static

import (
	"slices"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// TestAssignNearestMostViewers puts a swarm on the serving relay with room
// nearest the hub of most of its viewers, past full, unserving and ingress
// relays nearer it.
func TestAssignNearestMostViewers(t *testing.T) {
	v := &fleet.View{Telemetry: &fleet.Telemetry{}, Relays: map[fleet.RelayID]*fleet.RelayView{}}
	add := func(node string, at geo.City, serving bool, swarms int) fleet.RelayID {
		r := &fleet.RelayView{RelayReport: fleet.RelayReport{ID: fleet.RelayID{Account: "a", Node: node}, Serving: serving}, Place: geo.At(at)}
		for i := range swarms {
			r.Swarms = append(r.Swarms, fleet.SwarmID(rune('a'+i)))
		}
		v.Relays[r.ID] = r
		v.Telemetry.Relays = append(v.Telemetry.Relays, r.RelayReport)
		return r.ID
	}
	full := add("full", geo.London, true, fleet.MaxSwarms)
	add("down", geo.London, false, 0)
	in := add("ingress", geo.Amsterdam, true, 0)
	near := add("near", geo.Frankfurt, true, 0)
	add("far", geo.NewYork, true, 0)
	viewers := []fleet.PlaceCount{{Place: geo.At(geo.NewYork), N: 8}, {Place: geo.At(geo.London), N: 6}, {Place: geo.Locate(51.6, -0.1), N: 4}}
	v.Telemetry.Swarms = []fleet.SwarmReport{
		{ID: "s", Ingress: &in, Viewers: viewers},
		{ID: "kept", Relays: []fleet.RelayID{full}, Viewers: viewers},
		{ID: "few", Viewers: []fleet.PlaceCount{{Place: geo.At(geo.London), N: 9}}},
	}
	d := fleet.NewDesired()
	Assign(v, 10, d)
	if got := d.Swarms["s"]; !slices.Equal(got, []fleet.RelayID{near}) {
		t.Errorf("s on %v, want %v", got, near)
	}
	if got := d.Swarms["kept"]; !slices.Equal(got, []fleet.RelayID{full}) {
		t.Errorf("kept on %v", got)
	}
	if got, ok := d.Swarms["few"]; ok {
		t.Errorf("few on %v", got)
	}
}
