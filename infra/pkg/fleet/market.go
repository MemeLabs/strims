// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package fleet

import (
	"math"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// RelayCeilingMbps is the most one relay process sends: its one busy thread
// on a cpx32.
const RelayCeilingMbps = 1780

// Capacity is a plan's relay egress: the lesser of its advertised bandwidth
// and benchmark estimate, up to one relay's ceiling; 0 if it has neither.
func Capacity(p cloud.Plan) float64 {
	m := math.Inf(1)
	if p.NICMbps > 0 {
		m = float64(p.NICMbps)
	}
	if p.EgressMbps > 0 {
		m = min(m, p.EgressMbps)
	}
	if math.IsInf(m, 1) {
		return 0
	}
	return min(m, RelayCeilingMbps)
}

// Offering is an offer on one of its terms and what a planner needs of it.
type Offering struct {
	Account      string
	Offer        cloud.Offer
	Term         cloud.Term
	Plan         cloud.Plan
	Location     cloud.Location
	Place        geo.Place
	CapacityMbps float64
	// PerMbps is a month on Term at full load, in the base currency, over
	// the capacity.
	PerMbps float64
	fx      cloud.FX
}

// Cost is running the offering d of a Month at mbps, in the base currency;
// +Inf where it can't be priced.
func (o *Offering) Cost(d time.Duration, mbps float64) float64 {
	m, err := cloud.Cost(o.Offer, o.Term, d, cloud.Load{EgressMbps: mbps})
	if err != nil {
		return math.Inf(1)
	}
	b, err := o.fx.Convert(m)
	if err != nil {
		return math.Inf(1)
	}
	return b.Amount
}

// Egress is the offering's traffic terms in the base currency: the
// allowance a node adds to its pool, as a mean rate over a Month, and an
// hour at a Mbps past the pool's; 0 for both if unmetered, and +Inf for a
// rate that can't be converted.
func (o *Offering) Egress() (allowanceMbps, perMbpsHour float64) {
	tr := o.Offer.Traffic
	if !tr.Metered {
		return 0, 0
	}
	allowanceMbps = float64(tr.Included) * 8 / 1e6 / cloud.Month.Seconds()
	m, err := o.fx.Convert(tr.OveragePerGB)
	if err != nil {
		return allowanceMbps, math.Inf(1)
	}
	return allowanceMbps, m.Amount * time.Hour.Seconds() * 1e6 / 8 / 1e9
}

// PoolFreeMbps is the egress the offering's pool includes beside its
// nodes' allowances, as a mean rate over a Month; 0 if unmetered.
func (o *Offering) PoolFreeMbps() float64 {
	tr := o.Offer.Traffic
	if !tr.Metered {
		return 0
	}
	return float64(tr.PoolIncluded) * 8 / 1e6 / cloud.Month.Seconds()
}

// offerings are a catalog's offers on each of their terms with their
// places, capacities and prices.
func offerings(account string, cat *cloud.Catalog, fx cloud.FX) []Offering {
	plans := map[string]cloud.Plan{}
	for _, pl := range cat.Plans {
		plans[pl.ID] = pl
	}
	locs := map[string]cloud.Location{}
	for _, l := range cat.Locations {
		locs[l.ID] = l
	}
	var out []Offering
	for _, o := range cat.Offers {
		pl, l := plans[o.Plan], locs[o.Location]
		c := Capacity(pl)
		for _, t := range o.Terms {
			of := Offering{Account: account, Offer: o, Term: t, Plan: pl, Location: l, Place: geo.Locate(l.Lat, l.Lng), CapacityMbps: c, fx: fx}
			of.PerMbps = math.Inf(1)
			if c > 0 {
				of.PerMbps = of.Cost(cloud.Month, c) / c
			}
			out = append(out, of)
		}
	}
	return out
}
