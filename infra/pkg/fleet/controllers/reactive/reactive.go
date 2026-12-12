// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package reactive is a per-region autoscaler: it buys relays where the
// relays' viewers want more than its target use, drains and retires idle
// ones at their paid-through time, and puts busy swarms on the relays
// with room nearest their viewers.
package reactive

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"maps"
	"math"
	"slices"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
)

// Controller is the autoscaler.
type Controller struct {
	// MinViewers puts a swarm on relays; below half of it the swarm
	// leaves them.
	MinViewers int
	// RelayShare is the share of a swarm's stream rate relays carry.
	RelayShare float64
	TargetUse  float64
	LowUse     float64
	// Idle is how long a region stays below LowUse before a relay drains.
	Idle time.Duration
	// MaxCreates bounds the relays bought per step.
	MaxCreates int
	// MinMbps is the least capacity of an offer bought.
	MinMbps float64
	// MaxRelays bounds the relays a swarm is put on; 0 is no bound.
	MaxRelays int
	// Floor is the regions kept at least one relay, so viewers there can
	// bootstrap.
	Floor []string

	lowSince map[string]time.Time
	draining map[fleet.RelayID]bool
	seq      int
	viewer   fleet.Viewer
}

// New returns the autoscaler with its defaults.
func New() *Controller {
	return &Controller{MinViewers: 10, RelayShare: 0.75, TargetUse: 0.7, LowUse: 0.3, Idle: time.Hour, MaxCreates: 2, MinMbps: 150,
		Floor:    []string{"north-america", "europe", "asia"},
		viewer:   fleet.Viewer{CatalogTTL: 6 * time.Hour},
		lowSince: map[string]time.Time{}, draining: map[fleet.RelayID]bool{}}
}

func (c *Controller) Name() string            { return "reactive" }
func (c *Controller) Interval() time.Duration { return time.Minute }

func (c *Controller) Step(ctx context.Context, env fleet.Env) error {
	v, err := c.viewer.View(ctx, env)
	if err != nil {
		return err
	}
	now := env.Now()
	ids := slices.SortedFunc(maps.Keys(v.Relays), compareRelays)

	ingress := map[fleet.RelayID]bool{}
	for _, s := range v.Telemetry.Swarms {
		if s.Ingress != nil {
			ingress[*s.Ingress] = true
		}
	}
	want := map[string]float64{}
	for _, s := range v.Telemetry.Swarms {
		for _, vc := range s.Viewers {
			if r := v.Relays[vc.Relay]; r != nil {
				want[r.Region()] += float64(vc.N) * s.BitrateMbps * c.RelayShare / c.TargetUse
			}
		}
	}
	capacity, egress, count := map[string]float64{}, map[string]float64{}, map[string]int{}
	for _, id := range ids {
		r := v.Relays[id]
		switch r.State {
		case cloud.StateFailed:
			if err := c.delete(ctx, env, id); err != nil {
				return err
			}
			continue
		case cloud.StateDeleting:
			continue
		}
		if c.draining[id] {
			continue
		}
		capacity[r.Region()] += r.CapacityMbps
		egress[r.Region()] += r.EgressMbps
		count[r.Region()]++
		if r.Serving && !r.Routed {
			if err := env.DNS().SetRouted(ctx, id, true); err != nil && !errors.Is(err, cloud.ErrNotFound) {
				return err
			}
		}
	}

	for _, region := range c.Floor {
		if count[region] == 0 {
			want[region] = max(want[region], c.MinMbps)
		}
	}
	regions := slices.Sorted(maps.Keys(want))
	for _, region := range regions {
		for _, id := range ids {
			if capacity[region] >= want[region] {
				break
			}
			if r := v.Relays[id]; c.draining[id] && r.Region() == region && r.State == cloud.StateRunning {
				delete(c.draining, id)
				capacity[region] += r.CapacityMbps
				count[region]++
			}
		}
		if err := c.buy(ctx, env, v, region, capacity, count, want[region]); err != nil {
			return err
		}
	}

	for _, region := range slices.Sorted(maps.Keys(capacity)) {
		use := egress[region] / max(capacity[region], 1)
		if use >= c.LowUse || capacity[region] < 1.5*want[region] || count[region] <= 1 && slices.Contains(c.Floor, region) {
			c.lowSince[region] = time.Time{}
			continue
		}
		if c.lowSince[region].IsZero() {
			c.lowSince[region] = now
			continue
		}
		if now.Sub(c.lowSince[region]) < c.Idle {
			continue
		}
		var pick *fleet.RelayView
		for _, id := range ids {
			r := v.Relays[id]
			if r.Region() != region || c.draining[id] || ingress[id] || r.State != cloud.StateRunning {
				continue
			}
			if pick == nil || r.EgressMbps < pick.EgressMbps {
				pick = r
			}
		}
		if pick != nil {
			c.draining[pick.ID] = true
			c.lowSince[region] = time.Time{}
			if err := env.DNS().SetRouted(ctx, pick.ID, false); err != nil && !errors.Is(err, cloud.ErrNotFound) {
				return err
			}
		}
	}
	for _, id := range slices.SortedFunc(maps.Keys(c.draining), compareRelays) {
		if err := c.retire(ctx, env, v, id, ingress[id]); err != nil {
			return err
		}
	}
	return c.assign(ctx, env, v)
}

// buy orders the cheapest offers per Mbps in region until capacity covers
// want or MaxCreates is reached.
func (c *Controller) buy(ctx context.Context, env fleet.Env, v *fleet.View, region string, capacity map[string]float64, count map[string]int, want float64) error {
	if capacity[region] >= want {
		return nil
	}
	var offers []*fleet.Offering
	for _, o := range v.Offerings {
		if o.Place.Hub.Region() == region && o.CapacityMbps >= c.MinMbps {
			offers = append(offers, o)
		}
	}
	slices.SortStableFunc(offers, func(a, b *fleet.Offering) int { return cmp.Compare(a.PerMbps, b.PerMbps) })
	created := 0
	for _, o := range offers {
		if capacity[region] >= want || created >= c.MaxCreates {
			break
		}
		c.seq++
		_, err := env.Accounts().Get(o.Account).Create(ctx, cloud.NodeSpec{Name: fmt.Sprintf("reactive-%d", c.seq), Location: o.Offer.Location, Plan: o.Plan.ID})
		switch {
		case errors.Is(err, cloud.ErrSoldOut), errors.Is(err, cloud.ErrQuota):
			continue
		case err != nil:
			return err
		}
		created++
		capacity[region] += o.CapacityMbps
		count[region]++
	}
	return nil
}

// retire takes a draining relay's swarms off it and deletes it just before
// its paid time ends.
func (c *Controller) retire(ctx context.Context, env fleet.Env, v *fleet.View, id fleet.RelayID, ingress bool) error {
	r, ok := v.Relays[id]
	if !ok {
		delete(c.draining, id)
		return nil
	}
	for _, s := range r.Swarms {
		if err := env.Swarms().Unassign(ctx, s, id); err != nil {
			return err
		}
	}
	if ingress {
		return nil
	}
	n, err := env.Accounts().Get(id.Account).Get(ctx, id.Node)
	if errors.Is(err, cloud.ErrNotFound) {
		delete(c.draining, id)
		return nil
	} else if err != nil {
		return err
	}
	if n.PaidThrough.Sub(env.Now()) <= 2*c.Interval() {
		return c.delete(ctx, env, id)
	}
	return nil
}

func (c *Controller) delete(ctx context.Context, env fleet.Env, id fleet.RelayID) error {
	delete(c.draining, id)
	err := env.Accounts().Get(id.Account).Delete(ctx, id.Node)
	if errors.Is(err, cloud.ErrNotFound) {
		return nil
	}
	return err
}

// assign puts busy swarms on relays with room near their viewers until the
// relays' share of the swarm's rate is covered.
func (c *Controller) assign(ctx context.Context, env fleet.Env, v *fleet.View) error {
	spare := map[fleet.RelayID]float64{}
	room := map[fleet.RelayID]int{}
	for id, r := range v.Relays {
		if r.Serving && !c.draining[id] {
			spare[id] = r.CapacityMbps*c.TargetUse - r.EgressMbps
			room[id] = fleet.MaxSwarms - len(r.Swarms)
		}
	}
	swarms := slices.Clone(v.Telemetry.Swarms)
	slices.SortStableFunc(swarms, func(a, b fleet.SwarmReport) int { return cmp.Compare(b.ViewerCount(), a.ViewerCount()) })
	for _, s := range swarms {
		n := s.ViewerCount()
		if n < c.MinViewers/2 {
			for _, r := range s.Relays {
				if err := env.Swarms().Unassign(ctx, s.ID, r); err != nil {
					return err
				}
			}
			continue
		}
		if n < c.MinViewers {
			continue
		}
		need := float64(n) * s.BitrateMbps * c.RelayShare
		relays := slices.Clone(s.Relays)
		have := s.EgressMbps()
		on := map[fleet.RelayID]bool{}
		for _, r := range s.Relays {
			on[r] = true
		}
		if s.Ingress != nil {
			on[*s.Ingress] = true
		}
		byRegion := map[string]float64{}
		for _, vc := range s.Viewers {
			if r := v.Relays[vc.Relay]; r != nil {
				byRegion[r.Region()] += float64(vc.N) / float64(n)
			}
		}
		for have < need && (c.MaxRelays == 0 || len(relays) < c.MaxRelays) {
			var best fleet.RelayID
			bestScore := math.Inf(-1)
			for _, id := range slices.SortedFunc(maps.Keys(spare), compareRelays) {
				if on[id] || room[id] <= 0 || spare[id] <= 0 {
					continue
				}
				if sc := spare[id] * (1 + 2*byRegion[v.Relays[id].Region()]); sc > bestScore {
					best, bestScore = id, sc
				}
			}
			if math.IsInf(bestScore, -1) {
				break
			}
			if err := env.Swarms().Assign(ctx, s.ID, best); err != nil {
				room[best] = 0
				continue
			}
			got := min(spare[best], need-have)
			have += got
			spare[best] -= got
			room[best]--
			on[best] = true
			relays = append(relays, best)
		}
	}
	return nil
}

func compareRelays(a, b fleet.RelayID) int {
	return cmp.Or(cmp.Compare(a.Account, b.Account), cmp.Compare(a.Node, b.Node))
}
