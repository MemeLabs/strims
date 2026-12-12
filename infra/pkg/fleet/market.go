// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package fleet

import (
	"math"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

const (
	// DefaultNICDerate is an unmeasured plan's relay egress over its NIC's.
	DefaultNICDerate = 0.5
	// DefaultMbpsPerCPU is the relay egress per CPU of a plan with neither
	// a measurement nor a published NIC.
	DefaultMbpsPerCPU = 100
)

// Capacity is a plan's relay egress: its measured capacity, else its NIC's
// derated, else a rate per CPU; measured is false for the guesses.
func Capacity(p cloud.Plan, nicDerate, mbpsPerCPU float64) (mbps float64, measured bool) {
	m := math.Inf(1)
	if c := p.Capacity; c != nil {
		if c.EgressMbps > 0 {
			m = min(m, c.EgressMbps)
		}
		if c.EgressKpps > 0 {
			m = min(m, c.EgressKpps*1000*1200*8/1e6)
		}
		if c.RelayMbpsPerCPU > 0 {
			m = min(m, c.RelayMbpsPerCPU*float64(p.CPUs))
		}
	}
	switch {
	case !math.IsInf(m, 1):
		return m, true
	case p.NICMbps > 0:
		return float64(p.NICMbps) * nicDerate, false
	default:
		return float64(p.CPUs) * mbpsPerCPU, false
	}
}

// Offering is an offer and what a planner needs of it.
type Offering struct {
	Account      string
	Offer        cloud.Offer
	Plan         cloud.Plan
	Location     cloud.Location
	Place        geo.Place
	CapacityMbps float64
	Measured     bool
	// PerMbps is a month on the default term at full load, in the base
	// currency, over the capacity.
	PerMbps float64
}

// CatalogOfferings are a catalog's offers with their places, capacities
// and prices.
func CatalogOfferings(account string, cat *cloud.Catalog, fx cloud.FX) []*Offering {
	os := offerings(account, cat, fx)
	out := make([]*Offering, len(os))
	for i := range os {
		out[i] = &os[i]
	}
	return out
}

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
		c, m := Capacity(pl, DefaultNICDerate, DefaultMbpsPerCPU)
		of := Offering{Account: account, Offer: o, Plan: pl, Location: l, Place: geo.Locate(l.Lat, l.Lng), CapacityMbps: c, Measured: m}
		of.PerMbps = of.monthlyPerMbps(fx)
		out = append(out, of)
	}
	return out
}

func (o Offering) monthlyPerMbps(fx cloud.FX) float64 {
	m, err := cloud.MonthlyCost(o.Offer, o.Offer.Terms[0], cloud.Load{EgressMbps: o.CapacityMbps})
	if err != nil {
		return math.Inf(1)
	}
	b, err := fx.Convert(m)
	if err != nil || o.CapacityMbps <= 0 {
		return math.Inf(1)
	}
	return b.Amount / o.CapacityMbps
}
