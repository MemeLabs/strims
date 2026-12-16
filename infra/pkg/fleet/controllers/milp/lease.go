// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package milp

import (
	"context"
	"fmt"
	"maps"
	"math"
	"slices"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
	"github.com/MemeLabs/strims/infra/pkg/fleet/highs"
)

// leaseShares are the lease plan's blocks of a hub's hours, busiest first:
// the share of the hours each block reaches down to.
var leaseShares = []float64{0.02, 0.05, 0.1, 0.2, 0.35, 0.5, 0.75, 1}

// cancelMargin is how far ahead of its notice a relay is cancelled.
const cancelMargin = 6 * time.Hour

// usage is the relay supply the plans drew at each hub by hour: each hour's
// most, by the hub's name. A nil hour is one no plan saw.
type usage struct {
	Start time.Time            `json:"start"`
	Hours []map[string]float64 `json:"hours"`
}

// add records what a plan drew at now, keeping the last keep of hours.
func (u *usage) add(now time.Time, drawn map[geo.City]float64, keep time.Duration) {
	h := now.UTC().Truncate(time.Hour)
	if len(u.Hours) == 0 || h.Before(u.Start) {
		u.Start, u.Hours = h, nil
	}
	i := int(h.Sub(u.Start) / time.Hour)
	for len(u.Hours) <= i {
		u.Hours = append(u.Hours, nil)
	}
	if u.Hours[i] == nil {
		u.Hours[i] = map[string]float64{}
	}
	for city, mbps := range drawn {
		u.Hours[i][city.Name()] = max(u.Hours[i][city.Name()], mbps)
	}
	if n := max(int(keep/time.Hour), 1); len(u.Hours) > n {
		drop := len(u.Hours) - n
		u.Hours = slices.Clone(u.Hours[drop:])
		u.Start = u.Start.Add(time.Duration(drop) * time.Hour)
	}
}

// observed is the hours a plan saw.
func (u *usage) observed() int {
	n := 0
	for _, h := range u.Hours {
		if h != nil {
			n++
		}
	}
	return n
}

// block is a level of a hub's supply and the share of the hours it holds
// for, and the share of the hours that are its own.
type block struct {
	level, share, own float64
}

// blocks are a hub's leaseShares blocks, each at its busiest hour's level;
// nil if the hub drew nothing.
func (u *usage) blocks(hub string) []block {
	var xs []float64
	peak := 0.0
	for _, h := range u.Hours {
		if h != nil {
			xs = append(xs, h[hub])
			peak = max(peak, h[hub])
		}
	}
	if peak <= 0 {
		return nil
	}
	slices.SortFunc(xs, func(a, b float64) int { return -cmpFloat(a, b) })
	var bs []block
	from := 0
	for _, s := range leaseShares {
		to := min(int(math.Ceil(s*float64(len(xs)))), len(xs))
		if to <= from {
			continue
		}
		bs = append(bs, block{level: xs[from], share: float64(to) / float64(len(xs)), own: float64(to-from) / float64(len(xs))})
		from = to
	}
	return bs
}

func cmpFloat(a, b float64) int {
	switch {
	case a < b:
		return -1
	case a > b:
		return 1
	}
	return 0
}

// pendingBuy is an ordered lease buy waiting to appear in telemetry.
type pendingBuy struct {
	buy      fleet.Buy
	hub      geo.City
	capacity float64
	lead     time.Duration
	ordered  time.Time
}

// leasePlan is a lease solve's outcome.
type leasePlan struct {
	at     time.Time
	warmup bool
	// hold are the relays held, and ordered the buys held once they show,
	// by when a plan first ordered them.
	hold    map[fleet.RelayID]bool
	ordered map[string]time.Time
	pending []pendingBuy
	buys    []fleet.Buy
	// best is each planned hub's least cost per Mbps held among its
	// orderable offerings, +Inf for none.
	best map[geo.City]float64
}

// held is whether the lease plan holds r.
func (c *Controller) held(r *fleet.RelayView) bool {
	if c.lease == nil {
		return false
	}
	if c.lease.warmup && c.leaseTerm(term(r)) {
		return true
	}
	_, named := c.lease.ordered[r.Name]
	return c.lease.hold[r.ID] || named
}

// leaseTerm is whether a term commits, bills or needs notice past the
// horizon: one the lease plan ends.
func (c *Controller) leaseTerm(t cloud.Term) bool {
	return t.Commitment > c.Horizon || t.Increment > c.Horizon || t.Notice > 0
}

// holdable is whether nodes of o are worth holding through troughs: a lease
// term, or a capped one.
func (c *Controller) holdable(o *fleet.Offering) bool {
	return c.leaseTerm(o.Term) || o.Term.Cap != nil
}

// term is a relay's term; the zero term if its catalog no longer lists it.
func term(r *fleet.RelayView) cloud.Term {
	if r.Offering == nil {
		return cloud.Term{}
	}
	return r.Offering.Term
}

// runsOut is whether r is cancelled and runs out its paid time.
func (c *Controller) runsOut(r *fleet.RelayView, now time.Time) bool {
	return r.State == cloud.StateDeleting && term(r).Notice > 0 && now.Before(r.PaidThrough)
}

// holdCost is holding a new node of o through Lease at Util: its month,
// or its commitment if longer, over the horizon.
func (c *Controller) holdCost(o *fleet.Offering) float64 {
	return o.Cost(cloud.Month, c.Util*o.CapacityMbps) * max(c.Lease, o.Term.Commitment).Hours() / cloud.Month.Hours()
}

// layerCost is running a node of o for share of the hours through Lease at
// Util.
func (c *Controller) layerCost(o *fleet.Offering, share float64) float64 {
	return o.Cost(time.Duration(share*float64(cloud.Month)), c.Util*o.CapacityMbps) * c.Lease.Hours() / cloud.Month.Hours()
}

// layers is whether nodes of o may run share of the hours as needed: not
// on a lease term, and costing less than holding them.
func (c *Controller) layers(o *fleet.Offering, share float64) bool {
	return !c.leaseTerm(o.Term) && !(c.holdable(o) && c.layerCost(o, share) >= c.holdCost(o))
}

// keepHeld is what holding r through Lease adds to its bill: nothing until
// its paid time, its month at Util past it.
func (c *Controller) keepHeld(r *fleet.RelayView, now time.Time) float64 {
	from, end := now, now.Add(c.Lease)
	if r.PaidThrough.After(from) {
		from = r.PaidThrough
	}
	if !from.Before(end) {
		return 0
	}
	cost := r.Offering.Cost(cloud.Month, c.Util*r.CapacityMbps)
	if math.IsInf(cost, 0) {
		return 0
	}
	return cost * end.Sub(from).Hours() / cloud.Month.Hours()
}

// candidate is whether the lease plan may buy o.
func (c *Controller) candidate(o *fleet.Offering, now time.Time) bool {
	return o.CapacityMbps >= c.MinMbps && !math.IsInf(o.PerMbps, 0) && !c.avoided(o, now)
}

// leaseDue is whether a lease plan is due: none yet, LeaseEvery since the
// last, or an orderable offering to hold cheaper than its hub's best then.
func (c *Controller) leaseDue(v *fleet.View, now time.Time) bool {
	if c.lease == nil || now.Sub(c.lease.at) >= c.LeaseEvery {
		return true
	}
	for _, o := range v.Offerings {
		if best, ok := c.lease.best[o.Place.Hub]; ok && c.holdable(o) && c.candidate(o, now) &&
			c.holdCost(o)/(c.Util*o.CapacityMbps) < 0.99*best {
			return true
		}
	}
	return false
}

// leaseHub is a hub in the lease plan.
type leaseHub struct {
	blocks []block
	// holds are the offerings to buy and hold, layers those to run part of
	// the hours.
	holds, layers []*fleet.Offering
	relays        []*fleet.RelayView
	// pending is the capacity of the last plan's buys yet to show.
	pending float64
}

// leaseSolve picks the relays to hold through Lease and the nodes to buy
// and hold: per hub, the least cost of holding, of running nodes for the
// hours its supply needs them, and of the bad minutes it leaves.
func (c *Controller) leaseSolve(ctx context.Context, env fleet.Env, v *fleet.View, now time.Time) (*leasePlan, error) {
	lp := &leasePlan{at: now, hold: map[fleet.RelayID]bool{}, ordered: map[string]time.Time{}, best: map[geo.City]float64{}}
	if time.Duration(c.usage.observed())*time.Hour < max(c.LeaseWarmup, time.Hour) {
		lp.warmup = true
		return lp, nil
	}
	if err := c.solver(); err != nil {
		return nil, err
	}
	hubs := map[geo.City]*leaseHub{}
	for _, h := range c.usage.Hours {
		for name := range h {
			city, ok := geo.CityNamed(name)
			if _, seen := hubs[city]; !ok || seen {
				continue
			}
			if bs := c.usage.blocks(name); bs != nil {
				hubs[city] = &leaseHub{blocks: bs}
			}
		}
	}
	// The last plan's buys that haven't shown hold on while their lead time
	// may yet bring them.
	if prev := c.lease; prev != nil {
		shown := map[string]bool{}
		for _, r := range v.Relays {
			shown[r.Name] = true
		}
		for _, pb := range prev.pending {
			if shown[pb.buy.Spec.Name] || !now.Before(pb.ordered.Add(pb.lead+c.Grace)) {
				continue
			}
			if h := hubs[pb.hub]; h != nil {
				h.pending += c.Util * pb.capacity
				lp.buys = append(lp.buys, pb.buy)
				lp.ordered[pb.buy.Spec.Name] = pb.ordered
				lp.pending = append(lp.pending, pb)
			}
		}
	}
	type pick struct{ any, big *fleet.Offering }
	better := func(p *pick, o *fleet.Offering, cost func(*fleet.Offering) float64) {
		if p.any == nil || cost(o) < cost(p.any) {
			p.any = o
		}
		if o.CapacityMbps >= 1000 && (p.big == nil || cost(o) < cost(p.big)) {
			p.big = o
		}
	}
	perMbps := func(cost func(*fleet.Offering) float64) func(*fleet.Offering) float64 {
		return func(o *fleet.Offering) float64 { return cost(o) / (c.Util * o.CapacityMbps) }
	}
	holdPer := perMbps(c.holdCost)
	for _, city := range slices.Sorted(maps.Keys(hubs)) {
		h := hubs[city]
		lp.best[city] = math.Inf(1)
		var hold pick
		layer := make([]pick, len(h.blocks))
		for _, o := range v.Offerings {
			if o.Place.Hub != city || !c.candidate(o, now) {
				continue
			}
			if c.holdable(o) {
				better(&hold, o, holdPer)
				lp.best[city] = min(lp.best[city], holdPer(o))
			}
			for j, b := range h.blocks {
				if c.layers(o, b.share) {
					better(&layer[j], o, perMbps(func(o *fleet.Offering) float64 { return c.layerCost(o, b.share) }))
				}
			}
		}
		add := func(os []*fleet.Offering, o *fleet.Offering) []*fleet.Offering {
			if o != nil && !slices.Contains(os, o) {
				os = append(os, o)
			}
			return os
		}
		h.holds = add(add(nil, hold.any), hold.big)
		for _, p := range layer {
			h.layers = add(add(h.layers, p.any), p.big)
		}
	}
	for _, id := range sortedRelays(v.Relays) {
		r := v.Relays[id]
		if h := hubs[r.Place.Hub]; h != nil && r.Offering != nil && r.State != cloud.StateDeleting && c.counts(r, now) && c.holdable(r.Offering) {
			h.relays = append(h.relays, r)
		}
	}

	price := env.Price().Amount
	var m highs.Model
	holdVar := map[*fleet.Offering]highs.Var{}
	keepVar := map[fleet.RelayID]highs.Var{}
	for _, city := range slices.Sorted(maps.Keys(hubs)) {
		h := hubs[city]
		rows := make([][]highs.Term, len(h.blocks))
		all := func(v highs.Var, mbps float64) {
			for j := range rows {
				rows[j] = append(rows[j], highs.Term{V: v, C: mbps})
			}
		}
		for _, o := range h.holds {
			z := m.Var(0, float64(c.MaxBuy), c.holdCost(o), highs.Integer)
			holdVar[o] = z
			all(z, c.Util*o.CapacityMbps)
		}
		for _, r := range h.relays {
			k := m.Var(0, 1, c.keepHeld(r, now), highs.Binary)
			keepVar[r.ID] = k
			all(k, c.Util*r.CapacityMbps)
		}
		for _, o := range h.layers {
			for j, b := range h.blocks {
				if !c.layers(o, b.share) {
					continue
				}
				x := m.Var(0, math.Inf(1), c.layerCost(o, b.share), highs.Continuous)
				for i := 0; i <= j; i++ {
					rows[i] = append(rows[i], highs.Term{V: x, C: c.Util * o.CapacityMbps})
				}
			}
		}
		for j, b := range h.blocks {
			u := m.Var(0, math.Inf(1), price*60*b.own*c.Lease.Hours()*c.Uncovered/c.UnmeasuredMbps, highs.Continuous)
			rows[j] = append(rows[j], highs.Term{V: u, C: 1})
			m.Row(rows[j], highs.GE, b.level-h.pending)
		}
	}
	if len(holdVar)+len(keepVar) == 0 {
		return lp, nil
	}
	var holds []*fleet.Offering
	for _, city := range slices.Sorted(maps.Keys(hubs)) {
		holds = append(holds, hubs[city].holds...)
	}
	fitQuotas(&m, v, holds, holdVar)
	sol, err := highs.Solve(ctx, c.Highs, &m, highs.Options{Gap: c.Gap, AbsGap: c.AbsGap, MaxNodes: c.MaxNodes})
	if err != nil {
		return nil, fmt.Errorf("milp: lease: %w", err)
	}
	c.LeaseSolves++
	for id, k := range keepVar {
		if sol.Value(k) > 0.5 {
			lp.hold[id] = true
		}
	}
	for _, city := range slices.Sorted(maps.Keys(hubs)) {
		for _, o := range hubs[city].holds {
			for range int(math.Round(sol.Value(holdVar[o]))) {
				name := fmt.Sprintf("milp-lease-%d-%d", now.Unix(), len(lp.buys)+1)
				b := fleet.Buy{Account: o.Account, Spec: cloud.NodeSpec{Name: name, Location: o.Offer.Location, Plan: o.Plan.ID, Term: o.Term.Name}}
				lp.buys = append(lp.buys, b)
				lp.ordered[name] = now
				lp.pending = append(lp.pending, pendingBuy{buy: b, hub: city, capacity: o.CapacityMbps, lead: c.leadTime(o), ordered: now})
			}
		}
	}
	return lp, nil
}

// leadTime is an offering's lead time's p95, or its kind's.
func (c *Controller) leadTime(o *fleet.Offering) time.Duration {
	if o.Offer.LeadTime.P95 > 0 {
		return o.Offer.LeadTime.P95
	}
	return c.LeadTime[o.Plan.Kind]
}
