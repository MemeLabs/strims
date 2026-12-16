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
	// UnmeasuredMbps is a swarm's stream rate while no relay measures it.
	UnmeasuredMbps float64
	TargetUse      float64
	LowUse         float64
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
	viewer   fleet.Viewer
}

// New returns the autoscaler with its defaults.
func New() *Controller {
	return &Controller{MinViewers: 10, RelayShare: 0.75, UnmeasuredMbps: 6, TargetUse: 0.7, LowUse: 0.3, Idle: time.Hour, MaxCreates: 2, MinMbps: 150,
		Floor:    []string{"north-america", "europe", "asia"},
		viewer:   fleet.Viewer{MaxCommitment: time.Hour},
		lowSince: map[string]time.Time{}, draining: map[fleet.RelayID]bool{}}
}

func (c *Controller) Name() string            { return "reactive" }
func (c *Controller) Interval() time.Duration { return time.Minute }

func (c *Controller) Step(ctx context.Context, env fleet.Env) (*fleet.Desired, error) {
	v, err := c.viewer.View(ctx, env)
	if err != nil {
		return nil, err
	}
	now := env.Now()
	ids := slices.SortedFunc(maps.Keys(v.Relays), compareRelays)
	d := fleet.NewDesired()

	ingress := map[fleet.RelayID]bool{}
	for _, s := range v.Telemetry.Swarms {
		if s.Ingress != nil {
			ingress[*s.Ingress] = true
		}
	}
	want := map[string]float64{}
	for _, s := range v.Telemetry.Swarms {
		for _, pc := range s.Viewers {
			want[pc.Place.Hub.Region()] += float64(pc.N) * s.Bitrate(c.UnmeasuredMbps) * c.RelayShare / c.TargetUse
		}
	}
	capacity, egress, count := map[string]float64{}, map[string]float64{}, map[string]int{}
	for _, id := range ids {
		r := v.Relays[id]
		switch r.State {
		case cloud.StateFailed, cloud.StateStopped:
			delete(c.draining, id)
			continue
		case cloud.StateDeleting:
			continue
		}
		d.Keep[id] = true
		if r.Uncataloged || r.State == cloud.StateUnknown {
			if r.Serving {
				d.Routed[id] = true
			}
			continue
		}
		if c.draining[id] {
			continue
		}
		capacity[r.Region()] += r.CapacityMbps
		egress[r.Region()] += r.EgressMbps
		count[r.Region()]++
		if r.Serving {
			d.Routed[id] = true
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
		c.buy(d, v, now, region, capacity, count, want[region])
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
			delete(d.Routed, pick.ID)
		}
	}
	for _, id := range slices.SortedFunc(maps.Keys(c.draining), compareRelays) {
		c.retire(d, v, now, id, ingress[id])
	}
	c.assign(d, v)
	return d, nil
}

// buy orders the cheapest offers per Mbps in region until capacity covers
// want or MaxCreates is reached.
func (c *Controller) buy(d *fleet.Desired, v *fleet.View, now time.Time, region string, capacity map[string]float64, count map[string]int, want float64) {
	if capacity[region] >= want {
		return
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
		name := fmt.Sprintf("reactive-%d-%d", now.Unix(), len(d.Buys)+1)
		d.Buys = append(d.Buys, fleet.Buy{Account: o.Account, Spec: cloud.NodeSpec{Name: name, Location: o.Offer.Location, Plan: o.Plan.ID}})
		created++
		capacity[region] += o.CapacityMbps
		count[region]++
	}
}

// retire keeps a draining relay, without its swarms, until just before its
// paid time ends; an ingress relay stays.
func (c *Controller) retire(d *fleet.Desired, v *fleet.View, now time.Time, id fleet.RelayID, ingress bool) {
	r, ok := v.Relays[id]
	if !ok || r.State == cloud.StateDeleting {
		delete(c.draining, id)
		return
	}
	if !ingress && r.PaidThrough.Sub(now) <= 2*c.Interval() {
		delete(d.Keep, id)
		delete(c.draining, id)
	}
}

// assign puts busy swarms on relays with room near their viewers until the
// relays' share of the swarm's rate is covered.
func (c *Controller) assign(d *fleet.Desired, v *fleet.View) {
	spare := map[fleet.RelayID]float64{}
	room := map[fleet.RelayID]int{}
	for id, r := range v.Relays {
		if r.Serving && !c.draining[id] && d.Keep[id] {
			spare[id] = r.CapacityMbps*c.TargetUse - r.EgressMbps
			room[id] = fleet.MaxSwarms - len(r.Swarms)
		}
	}
	swarms := slices.Clone(v.Telemetry.Swarms)
	slices.SortStableFunc(swarms, func(a, b fleet.SwarmReport) int { return cmp.Compare(b.ViewerCount(), a.ViewerCount()) })
	for _, s := range swarms {
		n := s.ViewerCount()
		if n < c.MinViewers/2 {
			continue
		}
		var relays []fleet.RelayID
		for _, r := range s.Relays {
			if !c.draining[r] && d.Keep[r] {
				relays = append(relays, r)
			}
		}
		if n < c.MinViewers {
			if len(relays) > 0 {
				d.Swarms[s.ID] = relays
			}
			continue
		}
		need := float64(n) * s.Bitrate(c.UnmeasuredMbps) * c.RelayShare
		have := s.EgressMbps()
		on := map[fleet.RelayID]bool{}
		for _, r := range s.Relays {
			on[r] = true
		}
		if s.Ingress != nil {
			on[*s.Ingress] = true
		}
		byRegion := map[string]float64{}
		for _, pc := range s.Viewers {
			byRegion[pc.Place.Hub.Region()] += float64(pc.N) / float64(n)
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
			got := min(spare[best], need-have)
			have += got
			spare[best] -= got
			room[best]--
			on[best] = true
			relays = append(relays, best)
		}
		if len(relays) > 0 {
			slices.SortFunc(relays, compareRelays)
			d.Swarms[s.ID] = relays
		}
	}
}

func compareRelays(a, b fleet.RelayID) int {
	return cmp.Or(cmp.Compare(a.Account, b.Account), cmp.Compare(a.Node, b.Node))
}
