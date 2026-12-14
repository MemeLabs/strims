// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package static is a fixed fleet: a relay per region at its cheapest
// offer, each busy swarm on the relay nearest most of its viewers.
package static

import (
	"cmp"
	"context"
	"maps"
	"slices"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// Controller is the static fleet.
type Controller struct {
	// MinViewers puts a swarm on a relay; below half of it the swarm
	// leaves.
	MinViewers int
	// MinMbps is the least capacity of an offer bought.
	MinMbps float64
	viewer  fleet.Viewer
	built   bool
	buys    []fleet.Buy
	// seen are the names of the nodes the controller has seen.
	seen map[string]bool
}

// New returns the static fleet with its defaults.
func New() *Controller {
	return &Controller{MinViewers: 10, MinMbps: 150, viewer: fleet.Viewer{CatalogTTL: 6 * time.Hour, MaxCommitment: time.Hour}, seen: map[string]bool{}}
}

func (c *Controller) Name() string            { return "static" }
func (c *Controller) Interval() time.Duration { return time.Minute }

func (c *Controller) Step(ctx context.Context, env fleet.Env) (*fleet.Desired, error) {
	v, err := c.viewer.View(ctx, env)
	if err != nil {
		return nil, err
	}
	if !c.built {
		c.build(v)
		c.built = true
	}
	d := fleet.NewDesired()
	for _, r := range v.Telemetry.Relays {
		c.seen[r.Name] = true
		d.Keep[r.ID] = true
		if r.Serving {
			d.Routed[r.ID] = true
		}
	}
	for _, b := range c.buys {
		if !c.seen[b.Spec.Name] {
			d.Buys = append(d.Buys, b)
		}
	}
	Assign(v, c.MinViewers, d)
	return d, nil
}

// build plans a relay in each region at its offer cheapest per Mbps.
func (c *Controller) build(v *fleet.View) {
	best := map[string]*fleet.Offering{}
	for _, o := range v.Offerings {
		if o.CapacityMbps < c.MinMbps {
			continue
		}
		region := o.Place.Hub.Region()
		if b, ok := best[region]; !ok || o.PerMbps < b.PerMbps {
			best[region] = o
		}
	}
	for _, region := range slices.Sorted(maps.Keys(best)) {
		o := best[region]
		c.buys = append(c.buys, fleet.Buy{Account: o.Account, Spec: cloud.NodeSpec{Name: "static-" + region, Location: o.Offer.Location, Plan: o.Plan.ID}})
	}
}

// Assign puts each swarm of at least min viewers on the serving relay with
// room nearest the hub of most of its viewers, keeps the relays of the
// swarms it doesn't move, and takes swarms below min/2 off their relays.
func Assign(v *fleet.View, min int, d *fleet.Desired) {
	room := map[fleet.RelayID]int{}
	var serving []fleet.RelayID
	for _, r := range v.Telemetry.Relays {
		if r.Serving {
			serving = append(serving, r.ID)
			room[r.ID] = fleet.MaxSwarms - len(r.Swarms)
		}
	}
	for _, s := range v.Telemetry.Swarms {
		total := s.ViewerCount()
		if total < min/2 {
			for _, r := range s.Relays {
				room[r]++
			}
			continue
		}
		if total < min || len(s.Relays) > 0 {
			if len(s.Relays) > 0 {
				d.Swarms[s.ID] = slices.Clone(s.Relays)
			}
			continue
		}
		hubs := map[geo.City]int{}
		for _, pc := range s.Viewers {
			hubs[pc.Place.Hub] += pc.N
		}
		if len(hubs) == 0 {
			continue
		}
		hub := geo.At(slices.MaxFunc(slices.Sorted(maps.Keys(hubs)), func(a, b geo.City) int {
			return cmp.Or(cmp.Compare(hubs[a], hubs[b]), cmp.Compare(b, a))
		}))
		var best *fleet.RelayView
		for _, id := range serving {
			r := v.Relays[id]
			if room[id] <= 0 || (s.Ingress != nil && *s.Ingress == id) {
				continue
			}
			if best == nil || r.Place.RTT(hub) < best.Place.RTT(hub) {
				best = r
			}
		}
		if best != nil {
			d.Swarms[s.ID] = []fleet.RelayID{best.ID}
			room[best.ID]--
		}
	}
}
