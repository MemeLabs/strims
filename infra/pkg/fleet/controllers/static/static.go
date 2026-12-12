// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package static is a fixed fleet: a relay per region at its cheapest
// offer, each busy swarm on the relay most of its viewers bootstrap
// through.
package static

import (
	"cmp"
	"context"
	"maps"
	"slices"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
)

// Controller is the static fleet.
type Controller struct {
	// MinViewers puts a swarm on a relay; below half of it the swarm
	// leaves.
	MinViewers int
	// MinMbps is the least capacity of an offer bought.
	MinMbps float64
	built   bool
	buys    []fleet.Buy
	// seen are the names of the nodes the controller has seen.
	seen map[string]bool
}

// New returns the static fleet with its defaults.
func New() *Controller { return &Controller{MinViewers: 10, MinMbps: 150, seen: map[string]bool{}} }

func (c *Controller) Name() string            { return "static" }
func (c *Controller) Interval() time.Duration { return time.Minute }

func (c *Controller) Step(ctx context.Context, env fleet.Env) (*fleet.Desired, error) {
	if !c.built {
		if err := c.build(ctx, env); err != nil {
			return nil, err
		}
		c.built = true
	}
	t := env.Telemetry()
	d := fleet.NewDesired()
	for _, r := range t.Relays {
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
	Assign(t, c.MinViewers, d)
	return d, nil
}

// build plans a relay in each region at its offer cheapest per Mbps.
func (c *Controller) build(ctx context.Context, env fleet.Env) error {
	v, err := fleet.NewView(ctx, env)
	if err != nil {
		return err
	}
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
	return nil
}

// Assign puts each swarm of at least min viewers on the serving relay most
// of its viewers bootstrap through, or the next with room, keeps the
// relays of the swarms it doesn't move, and takes swarms below min/2 off
// their relays.
func Assign(t *fleet.Telemetry, min int, d *fleet.Desired) {
	room := map[fleet.RelayID]int{}
	serving := map[fleet.RelayID]bool{}
	for _, r := range t.Relays {
		if r.Serving {
			serving[r.ID] = true
			room[r.ID] = fleet.MaxSwarms - len(r.Swarms)
		}
	}
	for _, s := range t.Swarms {
		total := 0
		for _, v := range s.Viewers {
			total += v.N
		}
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
		vs := slices.Clone(s.Viewers)
		slices.SortStableFunc(vs, func(a, b fleet.RelayCount) int { return cmp.Compare(b.N, a.N) })
		for _, v := range vs {
			if !serving[v.Relay] || room[v.Relay] <= 0 || (s.Ingress != nil && *s.Ingress == v.Relay) {
				continue
			}
			d.Swarms[s.ID] = []fleet.RelayID{v.Relay}
			room[v.Relay]--
			break
		}
	}
}
