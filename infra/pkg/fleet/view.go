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
	// Down are the accounts whose catalog or availability failed: their
	// offers are left out, their relays kept.
	Down []string
	// Quotas are each account's limits on its nodes.
	Quotas map[string][]cloud.Quota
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
	// Uncataloged is set when the relay's account has no catalog yet or
	// the catalog lacks its location, so Plan, Place and CapacityMbps are
	// unknown.
	Uncataloged bool
}

// Region is the relay's continent-scale region.
func (r *RelayView) Region() string { return r.Place.Hub.Region() }

// Viewer builds views. It reads each account's catalog every view and
// rebuilds the account's offerings when the reading (its AsOf) changes,
// keeping the last while a read fails.
type Viewer struct {
	// MaxCommitment leaves out the offerings whose term commits longer; 0
	// leaves none out.
	MaxCommitment time.Duration
	at            map[string]time.Time
	offerings     map[string][]Offering
	index         map[string]map[termAt]int
	plans         map[string]map[string]cloud.Plan
	places        map[string]map[string]geo.Place
}

// termAt is an offer on a term; an empty term is the offer's first.
type termAt struct {
	cloud.PlanAt
	Term string
}

// NewView reads the accounts' catalogs and availability beside the
// telemetry.
func NewView(ctx context.Context, env Env) (*View, error) {
	return (&Viewer{}).View(ctx, env)
}

// View is the step's view.
func (vw *Viewer) View(ctx context.Context, env Env) (*View, error) {
	ps := env.Accounts()
	if vw.at == nil {
		vw.at, vw.offerings, vw.index = map[string]time.Time{}, map[string][]Offering{}, map[string]map[termAt]int{}
		vw.plans, vw.places = map[string]map[string]cloud.Plan{}, map[string]map[string]geo.Place{}
	}
	down := map[string]bool{}
	total := 0
	for _, p := range ps.List {
		name := p.Name()
		cat, err := p.Catalog(ctx)
		if err != nil {
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			down[name] = true
			continue
		}
		if at, ok := vw.at[name]; !ok || cat.AsOf.IsZero() || !cat.AsOf.Equal(at) {
			vw.at[name] = cat.AsOf
			os := offerings(name, cat, ps.FX)
			vw.offerings[name] = os
			vw.index[name] = make(map[termAt]int, len(os))
			for i, o := range os {
				pa := cloud.PlanAt{Plan: o.Offer.Plan, Location: o.Offer.Location}
				vw.index[name][termAt{pa, o.Term.Name}] = i
				if o.Term.Name == o.Offer.Terms[0].Name {
					vw.index[name][termAt{pa, ""}] = i
				}
			}
			vw.plans[name], vw.places[name] = map[string]cloud.Plan{}, map[string]geo.Place{}
			for _, pl := range cat.Plans {
				vw.plans[name][pl.ID] = pl
			}
			for _, l := range cat.Locations {
				vw.places[name][l.ID] = geo.Locate(l.Lat, l.Lng)
			}
		}
		total += len(vw.offerings[name])
	}
	v := &View{Telemetry: env.Telemetry(), Relays: map[RelayID]*RelayView{}, Offerings: make([]*Offering, 0, total), Quotas: map[string][]cloud.Quota{}}
	for _, r := range v.Telemetry.Relays {
		pl := vw.plans[r.ID.Account][r.Plan]
		place, hasLoc := vw.places[r.ID.Account][r.Location]
		_, hasCat := vw.plans[r.ID.Account]
		rv := &RelayView{RelayReport: r, Plan: pl, Place: place, CapacityMbps: Capacity(pl), Uncataloged: !hasCat || !hasLoc}
		if i, ok := vw.index[r.ID.Account][termAt{cloud.PlanAt{Plan: r.Plan, Location: r.Location}, r.Term}]; ok {
			rv.Offering = &vw.offerings[r.ID.Account][i]
		}
		v.Relays[r.ID] = rv
	}
	for _, p := range ps.List {
		if down[p.Name()] {
			v.Down = append(v.Down, p.Name())
			continue
		}
		av, err := p.Availability(ctx)
		if err != nil {
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			v.Down = append(v.Down, p.Name())
			continue
		}
		if len(av.Quotas) > 0 {
			v.Quotas[p.Name()] = av.Quotas
		}
		os := vw.offerings[p.Name()]
		orderable := make(map[cloud.PlanAt]bool, len(av.Orderable))
		for _, pa := range av.Orderable {
			orderable[pa] = true
		}
		for i := range os {
			committed := vw.MaxCommitment > 0 && os[i].Term.Commitment > vw.MaxCommitment
			pa := cloud.PlanAt{Plan: os[i].Offer.Plan, Location: os[i].Offer.Location}
			if orderable[pa] && !committed && cloud.Fits(av.Quotas, os[i].Plan, os[i].Offer.Location) {
				v.Offerings = append(v.Offerings, &os[i])
			}
		}
	}
	return v, nil
}

// ViewerCount is the swarm's viewers.
func (s *SwarmReport) ViewerCount() int {
	n := s.Unplaced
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

// Bitrate is BitrateMbps, or unmeasured while no relay measures it.
func (s *SwarmReport) Bitrate(unmeasured float64) float64 {
	if s.BitrateMbps > 0 {
		return s.BitrateMbps
	}
	return unmeasured
}
