// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package fleet

import (
	"context"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// MaxSwarms is the swarms a relay's autoseed seeds at most.
const MaxSwarms = 8

// View is a step's telemetry joined with the accounts' catalogs.
type View struct {
	Telemetry *Telemetry
	Relays    map[RelayID]*RelayView
	// Offerings are the orderable offers within the accounts' quotas.
	Offerings []*Offering
}

// RelayView is a relay's report and what its catalog says of it.
type RelayView struct {
	RelayReport
	Plan         cloud.Plan
	Place        geo.Place
	CapacityMbps float64
	// Offering is the relay's offer in its account's catalog; nil if the
	// catalog no longer lists it.
	Offering *Offering
}

// Region is the relay's continent-scale region.
func (r *RelayView) Region() string { return r.Place.Hub.Region() }

// Viewer builds views, keeping each account's catalog for CatalogTTL.
type Viewer struct {
	CatalogTTL time.Duration
	at         time.Time
	offerings  map[string][]Offering
	index      map[string]map[cloud.PlanAt]int
	total      int
	plans      map[string]map[string]cloud.Plan
	places     map[string]map[string]geo.Place
}

// NewView reads the accounts' catalogs and availability beside the
// telemetry.
func NewView(ctx context.Context, env Env) (*View, error) {
	return (&Viewer{}).View(ctx, env)
}

// View is the step's view.
func (vw *Viewer) View(ctx context.Context, env Env) (*View, error) {
	ps := env.Accounts()
	if vw.offerings == nil || env.Now().Sub(vw.at) >= vw.CatalogTTL {
		vw.at = env.Now()
		vw.offerings, vw.index, vw.total = map[string][]Offering{}, map[string]map[cloud.PlanAt]int{}, 0
		vw.plans, vw.places = map[string]map[string]cloud.Plan{}, map[string]map[string]geo.Place{}
		for _, p := range ps.List {
			cat, err := p.Catalog(ctx)
			if err != nil {
				return nil, err
			}
			os := offerings(p.Name(), cat, ps.FX)
			vw.offerings[p.Name()], vw.total = os, vw.total+len(os)
			vw.index[p.Name()] = make(map[cloud.PlanAt]int, len(os))
			for i, o := range os {
				vw.index[p.Name()][cloud.PlanAt{Plan: o.Offer.Plan, Location: o.Offer.Location}] = i
			}
			vw.plans[p.Name()], vw.places[p.Name()] = map[string]cloud.Plan{}, map[string]geo.Place{}
			for _, pl := range cat.Plans {
				vw.plans[p.Name()][pl.ID] = pl
			}
			for _, l := range cat.Locations {
				vw.places[p.Name()][l.ID] = geo.Locate(l.Lat, l.Lng)
			}
		}
	}
	v := &View{Telemetry: env.Telemetry(), Relays: map[RelayID]*RelayView{}, Offerings: make([]*Offering, 0, vw.total)}
	for _, r := range v.Telemetry.Relays {
		pl := vw.plans[r.ID.Account][r.Plan]
		c, _ := Capacity(pl, DefaultNICDerate, DefaultMbpsPerCPU)
		rv := &RelayView{RelayReport: r, Plan: pl, Place: vw.places[r.ID.Account][r.Location], CapacityMbps: c}
		if i, ok := vw.index[r.ID.Account][cloud.PlanAt{Plan: r.Plan, Location: r.Location}]; ok {
			rv.Offering = &vw.offerings[r.ID.Account][i]
		}
		v.Relays[r.ID] = rv
	}
	for _, p := range ps.List {
		av, err := p.Availability(ctx)
		if err != nil {
			return nil, err
		}
		os, idx := vw.offerings[p.Name()], vw.index[p.Name()]
		orderable := make([]bool, len(os))
		for _, pa := range av.Orderable {
			if i, ok := idx[pa]; ok {
				orderable[i] = true
			}
		}
		for i := range os {
			if orderable[i] && cloud.Fits(av.Quotas, os[i].Plan, os[i].Offer.Location) {
				v.Offerings = append(v.Offerings, &os[i])
			}
		}
	}
	return v, nil
}

// ViewerCount is the swarm's viewers.
func (s *SwarmReport) ViewerCount() int {
	n := 0
	for _, v := range s.Viewers {
		n += v.N
	}
	return n
}

// EgressMbps is the relays' upload to the swarm.
func (s *SwarmReport) EgressMbps() float64 {
	x := 0.0
	for _, e := range s.Egress {
		x += e.Mbps
	}
	return x
}
