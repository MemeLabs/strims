// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package static is a fixed fleet: a relay per region at its cheapest
// offer, each busy swarm on the relay most of its viewers bootstrap
// through.
package static

import (
	"cmp"
	"context"
	"errors"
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
}

// New returns the static fleet with its defaults.
func New() *Controller { return &Controller{MinViewers: 10, MinMbps: 150} }

func (c *Controller) Name() string            { return "static" }
func (c *Controller) Interval() time.Duration { return time.Minute }

func (c *Controller) Step(ctx context.Context, env fleet.Env) error {
	if !c.built {
		if err := c.build(ctx, env); err != nil {
			return err
		}
		c.built = true
	}
	t := env.Telemetry()
	for _, r := range t.Relays {
		if r.Serving && !r.Routed {
			if err := env.DNS().SetRouted(ctx, r.ID, true); err != nil {
				return err
			}
		}
	}
	return Assign(ctx, env, t, c.MinViewers)
}

// build buys a relay in each region at its offer cheapest per Mbps.
func (c *Controller) build(ctx context.Context, env fleet.Env) error {
	offers, err := fleet.Offerings(ctx, env.Accounts())
	if err != nil {
		return err
	}
	fx := env.Accounts().FX
	best := map[string]fleet.Offering{}
	for _, o := range offers {
		if o.CapacityMbps < c.MinMbps {
			continue
		}
		region := o.Place.Hub.Region()
		if b, ok := best[region]; !ok || o.MonthlyPerMbps(fx) < b.MonthlyPerMbps(fx) {
			best[region] = o
		}
	}
	for _, region := range slices.Sorted(maps.Keys(best)) {
		o := best[region]
		p := env.Accounts().Get(o.Account)
		_, err := p.Create(ctx, cloud.NodeSpec{Name: "static-" + region, Location: o.Offer.Location, Plan: o.Plan.ID})
		if err != nil && !errors.Is(err, cloud.ErrExists) && !errors.Is(err, cloud.ErrSoldOut) && !errors.Is(err, cloud.ErrQuota) {
			return err
		}
	}
	return nil
}

// Assign puts each swarm of at least min viewers on the serving relay most
// of its viewers bootstrap through, or the next with room, and takes
// swarms below min/2 off their relays.
func Assign(ctx context.Context, env fleet.Env, t *fleet.Telemetry, min int) error {
	room := map[fleet.RelayID]int{}
	serving := map[fleet.RelayID]bool{}
	for _, r := range t.Relays {
		if r.Serving {
			serving[r.ID] = true
			room[r.ID] = 8 - len(r.Swarms)
		}
	}
	for _, s := range t.Swarms {
		total := 0
		for _, v := range s.Viewers {
			total += v.N
		}
		if total < min/2 {
			for _, r := range s.Relays {
				if err := env.Swarms().Unassign(ctx, s.ID, r); err != nil {
					return err
				}
				room[r]++
			}
			continue
		}
		if total < min || len(s.Relays) > 0 {
			continue
		}
		vs := slices.Clone(s.Viewers)
		slices.SortStableFunc(vs, func(a, b fleet.RelayCount) int { return cmp.Compare(b.N, a.N) })
		for _, v := range vs {
			if !serving[v.Relay] || room[v.Relay] <= 0 || (s.Ingress != nil && *s.Ingress == v.Relay) {
				continue
			}
			if err := env.Swarms().Assign(ctx, s.ID, v.Relay); err == nil {
				room[v.Relay]--
				break
			}
		}
	}
	return nil
}
