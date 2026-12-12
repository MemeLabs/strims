// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package milp is a rolling-horizon fleet controller. Every solve it picks,
// with HiGHS, the hubs that carry each swarm and how much, the relays it
// keeps and the offers it buys, at the least of vendor cost over the
// horizon, the price of the bad minutes it leaves uncovered and the churn
// it causes. Between solves it maps the plan onto relays.
package milp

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
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
	"github.com/MemeLabs/strims/infra/pkg/fleet/highs"
)

// Controller is the solver.
type Controller struct {
	// SolveEvery is the time between solves; a swarm outgrowing its plan
	// solves sooner.
	SolveEvery time.Duration
	// Horizon is what a solve prices relays and bad minutes over.
	Horizon time.Duration
	// Lookahead is how far ahead a swarm's viewers are forecast.
	Lookahead time.Duration
	// Headroom is relay supply beyond a swarm's need, over its stream
	// rate, so it does not stall.
	Headroom float64
	// Util is the share of a relay's capacity a plan fills.
	Util float64
	// MinViewers puts a swarm in the model.
	MinViewers int
	// RelayShare is a swarm's need from relays over its stream rate before
	// telemetry shows it.
	RelayShare float64
	// HubsPerSwarm is the hubs nearest a swarm's viewers it may use.
	HubsPerSwarm int
	// MinMbps is the least capacity of an offer bought.
	MinMbps float64
	// MaxBuy bounds the nodes of one offer a solve buys.
	MaxBuy int
	// Uncovered weighs an uncovered viewer's bad minutes; above 1 for the
	// stalls a thin supply spreads.
	Uncovered float64
	// EtaRTT is the round trip at which the controller takes a path to
	// carry half as well.
	EtaRTT time.Duration
	// Reconnect is a viewer's relink when its relay leaves.
	Reconnect time.Duration
	Gap       float64
	// AbsGap is the solve's absolute gap in the base currency.
	AbsGap   float64
	MaxNodes int
	// Highs is the solver binary; empty finds it.
	Highs string
	// Floor is the regions kept at least one relay, so viewers there can
	// bootstrap.
	Floor []string

	viewer fleet.Viewer
	plan   *plan
	// assigned is what the controller put each swarm on; telemetry lags it.
	assigned map[fleet.SwarmID]map[fleet.RelayID]bool
	solvedAt time.Time
	tracks   map[fleet.SwarmID]*track
	seq      int
	// Solves counts the solves.
	Solves int
}

// New returns the solver with its defaults.
func New() *Controller {
	return &Controller{
		SolveEvery: 5 * time.Minute, Horizon: time.Hour, Lookahead: 10 * time.Minute, Headroom: 0.4, Util: 0.7,
		MinViewers: 3, RelayShare: 0.6, HubsPerSwarm: 3, MinMbps: 150, MaxBuy: 40, Uncovered: 2, EtaRTT: 180 * time.Millisecond,
		Reconnect: 5 * time.Second, Gap: 0.02, AbsGap: 0.05, MaxNodes: 2000, Floor: []string{"north-america", "europe", "asia"},
		viewer: fleet.Viewer{CatalogTTL: 6 * time.Hour}, tracks: map[fleet.SwarmID]*track{},
		assigned: map[fleet.SwarmID]map[fleet.RelayID]bool{},
	}
}

func (c *Controller) Name() string            { return "milp" }
func (c *Controller) Interval() time.Duration { return time.Minute }

// track is a swarm's viewer trend and relay share.
type track struct {
	n, slope float64
	at       time.Time
	share    float64
}

// plan is a solve's outcome.
type plan struct {
	// flows are the Mbps each swarm draws at each hub.
	flows map[fleet.SwarmID]map[geo.City]float64
	keep  map[fleet.RelayID]bool
	// viewers are the swarms' viewers the plan was made for.
	viewers map[fleet.SwarmID]float64
}

func (c *Controller) Step(ctx context.Context, env fleet.Env) error {
	v, err := c.viewer.View(ctx, env)
	if err != nil {
		return err
	}
	now := env.Now()
	c.observe(v, now)
	for _, rs := range c.assigned {
		for id := range rs {
			if r := v.Relays[id]; r == nil || !r.Serving {
				delete(rs, id)
			}
		}
	}
	for _, id := range sortedRelays(v.Relays) {
		if v.Relays[id].State == cloud.StateFailed {
			if err := deleteRelay(ctx, env, id); err != nil {
				return err
			}
		}
	}
	if c.plan == nil || now.Sub(c.solvedAt) >= c.SolveEvery || c.outgrown(v) {
		p, err := c.solve(ctx, env, v)
		if err != nil {
			return err
		}
		c.plan, c.solvedAt = p, now
	}
	return c.apply(ctx, env, v)
}

// observe updates each swarm's trend and relay share.
func (c *Controller) observe(v *fleet.View, now time.Time) {
	live := map[fleet.SwarmID]bool{}
	for i := range v.Telemetry.Swarms {
		s := &v.Telemetry.Swarms[i]
		live[s.ID] = true
		n := float64(s.ViewerCount())
		t, ok := c.tracks[s.ID]
		if !ok {
			c.tracks[s.ID] = &track{n: n, at: now, share: c.RelayShare}
			continue
		}
		if dt := now.Sub(t.at).Minutes(); dt > 0 {
			t.slope = 0.5*t.slope + 0.5*(n-t.n)/dt
		}
		t.n, t.at = n, now
		if eg := s.EgressMbps(); eg > 0 && n > 0 {
			obs, saturated := 0.0, false
			for _, e := range s.Egress {
				if r := v.Relays[e.Relay]; r != nil {
					obs += e.Mbps * c.eta(r.Place, viewerWeights(v, s))
					saturated = saturated || r.EgressMbps >= 0.9*r.CapacityMbps
				}
			}
			obs /= n * s.BitrateMbps
			// A saturated relay shows what it could give, not what the
			// swarm needs.
			next := 0.8*t.share + 0.2*min(1, obs)
			if !saturated || next > t.share {
				t.share = next
			}
		}
	}
	for id := range c.tracks {
		if !live[id] {
			delete(c.tracks, id)
		}
	}
}

// outgrown is whether a swarm has half again the viewers its plan was made
// for.
func (c *Controller) outgrown(v *fleet.View) bool {
	for i := range v.Telemetry.Swarms {
		s := &v.Telemetry.Swarms[i]
		n := float64(s.ViewerCount())
		if n >= 50 && n > 1.5*c.plan.viewers[s.ID] {
			return true
		}
	}
	return false
}

func (c *Controller) eta(p geo.Place, w map[geo.City]float64) float64 {
	e, total := 0.0, 0.0
	for _, city := range slices.Sorted(maps.Keys(w)) {
		rtt := p.RTT(geo.At(city))
		e += w[city] / (1 + rtt.Seconds()/c.EtaRTT.Seconds())
		total += w[city]
	}
	if total == 0 {
		return 1
	}
	return e / total
}

// viewerWeights are a swarm's viewers by the hub of the relay they
// bootstrapped through, which the latency name picked near them.
func viewerWeights(v *fleet.View, s *fleet.SwarmReport) map[geo.City]float64 {
	w := map[geo.City]float64{}
	for _, rc := range s.Viewers {
		if r := v.Relays[rc.Relay]; r != nil {
			w[r.Place.Hub] += float64(rc.N)
		}
	}
	return w
}

// swarm is a swarm in the model.
type swarm struct {
	rep     *fleet.SwarmReport
	n       float64
	w       map[geo.City]float64
	need    float64
	ingress geo.City
	hasIn   bool
	// current is the share of the swarm's relay supply each hub gave.
	current map[geo.City]float64
}

// hub is a city's relays and offers.
type hub struct {
	city   geo.City
	place  geo.Place
	relays []*fleet.RelayView
	offers []*fleet.Offering
}

func (c *Controller) solve(ctx context.Context, env fleet.Env, v *fleet.View) (*plan, error) {
	if c.Highs == "" {
		p, err := highs.Find()
		if err != nil {
			return nil, err
		}
		c.Highs = p
	}
	now := env.Now()
	T := c.Horizon.Hours()
	price := env.Price().Amount

	hubs := map[geo.City]*hub{}
	hubOf := func(p geo.Place) *hub {
		h, ok := hubs[p.Hub]
		if !ok {
			h = &hub{city: p.Hub, place: p}
			hubs[p.Hub] = h
		}
		if p.SpurKm < h.place.SpurKm {
			h.place = p
		}
		return h
	}
	for _, id := range sortedRelays(v.Relays) {
		r := v.Relays[id]
		if r.State == cloud.StateProvisioning || r.State == cloud.StateRunning {
			h := hubOf(r.Place)
			h.relays = append(h.relays, r)
		}
	}
	best := map[geo.City][2]*fleet.Offering{}
	for _, o := range v.Offerings {
		if o.CapacityMbps < c.MinMbps || math.IsInf(o.PerMbps, 0) {
			continue
		}
		b := best[o.Place.Hub]
		if b[0] == nil || o.PerMbps < b[0].PerMbps {
			b[0] = o
		}
		if o.CapacityMbps >= 1000 && (b[1] == nil || o.PerMbps < b[1].PerMbps) {
			b[1] = o
		}
		best[o.Place.Hub] = b
	}
	for _, city := range slices.Sorted(maps.Keys(best)) {
		h := hubOf(best[city][0].Place)
		for _, o := range best[city] {
			if o != nil && !slices.Contains(h.offers, o) {
				h.offers = append(h.offers, o)
			}
		}
	}
	cities := slices.Sorted(maps.Keys(hubs))

	var oracle map[fleet.SwarmID][]int
	if o := env.Oracle(); o != nil {
		oracle = o.Viewers(now.Add(c.Lookahead))
	}
	var swarms []*swarm
	for i := range v.Telemetry.Swarms {
		s := &v.Telemetry.Swarms[i]
		t := c.tracks[s.ID]
		n := float64(s.ViewerCount())
		w := viewerWeights(v, s)
		if oracle != nil {
			if by, ok := oracle[s.ID]; ok {
				n, w = 0, map[geo.City]float64{}
				for city, k := range by {
					if k > 0 {
						n += float64(k)
						w[geo.City(city)] += float64(k)
					}
				}
			}
		} else if t != nil {
			n += max(0, t.slope) * c.Lookahead.Minutes()
		}
		if n < float64(c.MinViewers) && len(c.assigned[s.ID]) == 0 {
			continue
		}
		share := c.RelayShare
		if t != nil {
			share = t.share
		}
		sw := &swarm{rep: s, n: n, w: w, need: n * s.BitrateMbps * (share + c.Headroom), current: map[geo.City]float64{}}
		if n < float64(c.MinViewers) {
			sw.need = 0
		}
		if s.Ingress != nil {
			if r := v.Relays[*s.Ingress]; r != nil {
				sw.ingress, sw.hasIn = r.Place.Hub, true
			}
		}
		eg := s.EgressMbps()
		for _, e := range s.Egress {
			if r := v.Relays[e.Relay]; r != nil && eg > 0 {
				sw.current[r.Place.Hub] += e.Mbps / eg
			}
		}
		for _, id := range sortedRelays(c.assigned[s.ID]) {
			if r := v.Relays[id]; r != nil {
				if _, ok := sw.current[r.Place.Hub]; !ok {
					sw.current[r.Place.Hub] = 0
				}
			}
		}
		swarms = append(swarms, sw)
	}

	var m highs.Model
	type sh struct {
		s    *swarm
		city geo.City
	}
	flow := map[sh]highs.Var{}
	use := map[sh]highs.Var{}
	capTerms := map[geo.City][]highs.Term{}
	slotTerms := map[geo.City][]highs.Term{}
	for _, s := range swarms {
		if s.need <= 0 {
			continue
		}
		eta := map[geo.City]float64{}
		for _, city := range cities {
			eta[city] = c.eta(hubs[city].place, s.w)
		}
		cands := slices.Clone(cities)
		slices.SortStableFunc(cands, func(a, b geo.City) int { return cmp.Compare(eta[b], eta[a]) })
		cands = cands[:min(len(cands), c.HubsPerSwarm)]
		for city := range s.current {
			if _, ok := hubs[city]; ok && !slices.Contains(cands, city) {
				cands = append(cands, city)
			}
		}
		if s.hasIn && !slices.Contains(cands, s.ingress) {
			if _, ok := hubs[s.ingress]; ok {
				cands = append(cands, s.ingress)
			}
		}
		slices.Sort(cands)
		r := s.rep.BitrateMbps
		u := m.Var(0, math.Inf(1), price*60*T*c.Uncovered/r, highs.Continuous)
		cover := []highs.Term{{V: u, C: 1}}
		for _, city := range cands {
			k := sh{s, city}
			bigM := s.need / eta[city]
			f := m.Var(0, bigM, 1e-6, highs.Continuous)
			flow[k] = f
			cover = append(cover, highs.Term{V: f, C: eta[city]})
			capTerms[city] = append(capTerms[city], highs.Term{V: f, C: 1})
			if s.hasIn && city == s.ingress {
				continue
			}
			churn := 0.0
			if sh, ok := s.current[city]; ok {
				churn = price * float64(s.rep.ViewerCount()) * max(sh, 0.05) * c.Reconnect.Minutes()
			}
			z := m.Var(0, 1, 1e-4-churn, highs.Binary)
			use[k] = z
			m.Row([]highs.Term{{V: f, C: 1}, {V: z, C: -bigM}}, highs.LE, 0)
			slotTerms[city] = append(slotTerms[city], highs.Term{V: z, C: 1})
		}
		m.Row(cover, highs.GE, s.need)
	}

	keep := map[fleet.RelayID]highs.Var{}
	buy := map[*fleet.Offering]highs.Var{}
	ingress := map[fleet.RelayID]int{}
	for _, s := range swarms {
		if s.rep.Ingress != nil {
			ingress[*s.rep.Ingress]++
		}
	}
	floor := map[string][]highs.Term{}
	for _, city := range cities {
		h := hubs[city]
		capRow := slices.Clone(capTerms[city])
		slotRow := slices.Clone(slotTerms[city])
		for _, r := range h.relays {
			lo := 0.0
			if ingress[r.ID] > 0 {
				lo = 1
			}
			k := m.Var(lo, 1, c.keepCost(ctx, env, r, now, T), highs.Binary)
			keep[r.ID] = k
			floor[city.Region()] = append(floor[city.Region()], highs.Term{V: k, C: 1})
			capRow = append(capRow, highs.Term{V: k, C: -(c.Util*r.CapacityMbps - float64(ingress[r.ID])*5)})
			slotRow = append(slotRow, highs.Term{V: k, C: -fleet.MaxSwarms})
		}
		for _, o := range h.offers {
			n := m.Var(0, float64(c.MaxBuy), c.buyCost(o, T), highs.Integer)
			buy[o] = n
			floor[city.Region()] = append(floor[city.Region()], highs.Term{V: n, C: 1})
			capRow = append(capRow, highs.Term{V: n, C: -c.Util * o.CapacityMbps})
			slotRow = append(slotRow, highs.Term{V: n, C: -fleet.MaxSwarms})
		}
		m.Row(capRow, highs.LE, 0)
		m.Row(slotRow, highs.LE, 0)
	}

	for _, region := range c.Floor {
		m.Row(floor[region], highs.GE, 1)
	}

	sol, err := highs.Solve(ctx, c.Highs, &m, highs.Options{Gap: c.Gap, AbsGap: c.AbsGap, MaxNodes: c.MaxNodes})
	if err != nil {
		return nil, fmt.Errorf("milp: %w", err)
	}
	c.Solves++

	p := &plan{flows: map[fleet.SwarmID]map[geo.City]float64{}, keep: map[fleet.RelayID]bool{}, viewers: map[fleet.SwarmID]float64{}}
	for _, s := range swarms {
		p.viewers[s.rep.ID] = float64(s.rep.ViewerCount())
	}
	for k, f := range flow {
		if x := sol.Value(f); x > 1e-6 {
			if z, ok := use[k]; ok && sol.Value(z) < 0.5 {
				continue
			}
			if p.flows[k.s.rep.ID] == nil {
				p.flows[k.s.rep.ID] = map[geo.City]float64{}
			}
			p.flows[k.s.rep.ID][k.city] = x
		}
	}
	for id, k := range keep {
		p.keep[id] = sol.Value(k) > 0.5
	}
	for _, city := range cities {
		for _, o := range hubs[city].offers {
			for range int(math.Round(sol.Value(buy[o]))) {
				c.seq++
				_, err := env.Accounts().Get(o.Account).Create(ctx, cloud.NodeSpec{Name: fmt.Sprintf("milp-%d", c.seq), Location: o.Offer.Location, Plan: o.Plan.ID})
				if errors.Is(err, cloud.ErrSoldOut) || errors.Is(err, cloud.ErrQuota) {
					break
				} else if err != nil {
					return nil, err
				}
			}
		}
	}
	return p, nil
}

// buyCost is a new node's charge over the horizon at full load, its
// shortest billing included, with a premium for the capacity its lead
// time loses.
func (c *Controller) buyCost(o *fleet.Offering, T float64) float64 {
	t := o.Offer.Terms[0]
	hours := max(T, t.Increment.Hours(), t.Commitment.Hours())
	return 1.1*o.PerMbps*o.CapacityMbps/cloud.Month.Hours()*hours + t.Setup.Amount
}

// keepCost is what keeping a relay through the horizon adds to its bill,
// prorated past its paid time.
func (c *Controller) keepCost(ctx context.Context, env fleet.Env, r *fleet.RelayView, now time.Time, T float64) float64 {
	if r.Offering == nil {
		return 0
	}
	n, err := env.Accounts().Get(r.ID.Account).Get(ctx, r.ID.Node)
	if err != nil {
		return 0
	}
	end := now.Add(time.Duration(T * float64(time.Hour)))
	from := now
	if n.PaidThrough.After(now) {
		from = n.PaidThrough
	}
	if !from.Before(end) {
		return 0
	}
	return r.Offering.PerMbps * r.Offering.CapacityMbps / cloud.Month.Hours() * end.Sub(from).Hours()
}

// apply routes the kept relays, retires the rest at their paid time, and
// puts each swarm on enough relays at each hub of its plan.
func (c *Controller) apply(ctx context.Context, env fleet.Env, v *fleet.View) error {
	p := c.plan
	now := env.Now()
	type budget struct {
		r     *fleet.RelayView
		mbps  float64
		slots int
	}
	byHub := map[geo.City][]*budget{}
	ingress := map[fleet.RelayID]bool{}
	for i := range v.Telemetry.Swarms {
		if in := v.Telemetry.Swarms[i].Ingress; in != nil {
			ingress[*in] = true
		}
	}
	for _, id := range sortedRelays(v.Relays) {
		r := v.Relays[id]
		if r.State != cloud.StateRunning {
			continue
		}
		kept, planned := p.keep[id]
		if planned && !kept && !ingress[id] {
			if r.Routed {
				if err := env.DNS().SetRouted(ctx, id, false); err != nil && !errors.Is(err, cloud.ErrNotFound) {
					return err
				}
			}
			n, err := env.Accounts().Get(id.Account).Get(ctx, id.Node)
			if err == nil && n.PaidThrough.Sub(now) <= 2*c.Interval() {
				if err := deleteRelay(ctx, env, id); err != nil {
					return err
				}
			}
			continue
		}
		if r.Serving && !r.Routed {
			if err := env.DNS().SetRouted(ctx, id, true); err != nil && !errors.Is(err, cloud.ErrNotFound) {
				return err
			}
		}
		if r.Serving {
			byHub[r.Place.Hub] = append(byHub[r.Place.Hub], &budget{r: r, mbps: c.Util * r.CapacityMbps, slots: fleet.MaxSwarms})
		}
	}

	want := map[fleet.SwarmID]map[fleet.RelayID]bool{}
	type demand struct {
		s    *fleet.SwarmReport
		city geo.City
		mbps float64
	}
	var ds []demand
	for i := range v.Telemetry.Swarms {
		s := &v.Telemetry.Swarms[i]
		want[s.ID] = map[fleet.RelayID]bool{}
		scale := 1.0
		if planned := p.viewers[s.ID]; planned > 0 {
			scale = max(1, float64(s.ViewerCount())/planned)
		}
		for _, city := range slices.Sorted(maps.Keys(p.flows[s.ID])) {
			ds = append(ds, demand{s, city, p.flows[s.ID][city] * scale})
		}
	}
	slices.SortStableFunc(ds, func(a, b demand) int { return cmp.Compare(b.mbps, a.mbps) })
	// Relays a swarm is on keep it first; then the largest demands take the
	// relays with the most room.
	left := make([]float64, len(ds))
	for i, d := range ds {
		left[i] = d.mbps
		for _, b := range byHub[d.city] {
			isIngress := d.s.Ingress != nil && b.r.ID == *d.s.Ingress
			if left[i] <= 0 || !(isIngress || c.assigned[d.s.ID][b.r.ID]) {
				continue
			}
			take := min(left[i], b.mbps)
			b.mbps -= take
			left[i] -= take
			if !isIngress {
				b.slots--
				want[d.s.ID][b.r.ID] = true
			}
		}
	}
	for i, d := range ds {
		for left[i] > 1e-6 {
			var pick *budget
			for _, b := range byHub[d.city] {
				if !want[d.s.ID][b.r.ID] && b.slots > 0 && b.mbps > 0 && (pick == nil || b.mbps > pick.mbps) &&
					(d.s.Ingress == nil || b.r.ID != *d.s.Ingress) {
					pick = b
				}
			}
			if pick == nil {
				break
			}
			take := min(left[i], pick.mbps)
			pick.mbps -= take
			pick.slots--
			left[i] -= take
			want[d.s.ID][pick.r.ID] = true
		}
	}
	for _, id := range slices.Sorted(maps.Keys(c.assigned)) {
		for _, r := range sortedRelays(c.assigned[id]) {
			if !want[id][r] {
				if err := env.Swarms().Unassign(ctx, id, r); err != nil && !errors.Is(err, cloud.ErrNotFound) {
					return err
				}
				delete(c.assigned[id], r)
			}
		}
		if len(c.assigned[id]) == 0 {
			delete(c.assigned, id)
		}
	}
	for _, id := range slices.Sorted(maps.Keys(want)) {
		for _, r := range sortedRelays(want[id]) {
			if c.assigned[id][r] {
				continue
			}
			// A full relay refuses; the next step tries again.
			if env.Swarms().Assign(ctx, id, r) == nil {
				if c.assigned[id] == nil {
					c.assigned[id] = map[fleet.RelayID]bool{}
				}
				c.assigned[id][r] = true
			}
		}
	}
	return nil
}

func deleteRelay(ctx context.Context, env fleet.Env, id fleet.RelayID) error {
	err := env.Accounts().Get(id.Account).Delete(ctx, id.Node)
	if errors.Is(err, cloud.ErrNotFound) {
		return nil
	}
	return err
}

func sortedRelays[V any](m map[fleet.RelayID]V) []fleet.RelayID {
	return slices.SortedFunc(maps.Keys(m), func(a, b fleet.RelayID) int {
		return cmp.Or(cmp.Compare(a.Account, b.Account), cmp.Compare(a.Node, b.Node))
	})
}
