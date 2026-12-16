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
	"encoding/json"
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
	// UnmeasuredMbps is a swarm's stream rate while no relay measures it.
	UnmeasuredMbps float64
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
	// LeadTime is the lead time's p95 of an offer with none measured, by
	// plan kind.
	LeadTime map[cloud.PlanKind]time.Duration
	// Grace is how long past its lead time's p95 a node may take to serve
	// before its capacity stops counting: its boot, its report's delay and
	// the lead time's tail.
	Grace time.Duration
	// Avoid is how long an account's location is left out of the buys once
	// a relay there stopped counting.
	Avoid time.Duration
	// Lease is the horizon the lease plan holds relays over, on month
	// terms and capped ones; 0 plans no leases.
	Lease time.Duration
	// LeaseEvery is the time between lease plans; an offering to hold
	// cheaper than its hub's best plans sooner.
	LeaseEvery time.Duration
	// LeaseWarmup is the history of the plans' supply a lease plan needs.
	LeaseWarmup time.Duration
	// Wind is how long before a cancelled relay ends that it is unrouted
	// and its swarms move off.
	Wind time.Duration

	viewer   fleet.Viewer
	plan     *plan
	solvedAt time.Time
	tracks   map[fleet.SwarmID]*track
	// avoid is when each account's avoided locations may be bought at again.
	avoid map[string]map[string]time.Time
	lease *leasePlan
	usage *usage
	// Solves and LeaseSolves count the solves.
	Solves, LeaseSolves int
}

// New returns the solver with its defaults.
func New() *Controller {
	return &Controller{
		SolveEvery: 5 * time.Minute, Horizon: time.Hour, Lookahead: 10 * time.Minute, Headroom: 0.4, Util: 0.7,
		MinViewers: 3, RelayShare: 0.6, UnmeasuredMbps: 6, HubsPerSwarm: 3, MinMbps: 150, MaxBuy: 40, Uncovered: 2, EtaRTT: 120 * time.Millisecond,
		Reconnect: 5 * time.Second, Gap: 0.02, AbsGap: 0.05, MaxNodes: 2000, Floor: []string{"north-america", "europe", "asia"},
		LeadTime: map[cloud.PlanKind]time.Duration{cloud.KindCloud: 5 * time.Minute, cloud.KindMetal: 7 * 24 * time.Hour},
		Grace:    20 * time.Minute, Avoid: time.Hour, LeaseEvery: time.Hour, LeaseWarmup: 72 * time.Hour, Wind: 30 * time.Minute,
		viewer: fleet.Viewer{}, tracks: map[fleet.SwarmID]*track{}, avoid: map[string]map[string]time.Time{}, usage: &usage{},
	}
}

func (c *Controller) Name() string            { return "milp" }
func (c *Controller) Interval() time.Duration { return time.Minute }

// track is a swarm's viewer trend and relay share.
type track struct {
	N, Slope float64
	At       time.Time
	Share    float64
}

var _ fleet.Persistent = (*Controller)(nil)

// saved is what a restart keeps.
type saved struct {
	// Tracks are the swarms' trends and learned relay shares.
	Tracks map[fleet.SwarmID]*track `json:"tracks"`
	// Avoid outlives the relays that set it.
	Avoid map[string]map[string]time.Time `json:"avoid"`
	// Usage is the supply the plans drew, which lease plans size from.
	Usage *usage `json:"usage,omitempty"`
}

func (c *Controller) Save() ([]byte, error) {
	sv := saved{Tracks: c.tracks, Avoid: c.avoid}
	if c.Lease > 0 {
		sv.Usage = c.usage
	}
	return json.Marshal(sv)
}

func (c *Controller) Load(b []byte) error {
	var sv saved
	if err := json.Unmarshal(b, &sv); err != nil {
		return err
	}
	if sv.Tracks == nil {
		sv.Tracks = map[fleet.SwarmID]*track{}
	}
	if sv.Avoid == nil {
		sv.Avoid = map[string]map[string]time.Time{}
	}
	if sv.Usage == nil {
		sv.Usage = &usage{}
	}
	c.tracks, c.avoid, c.usage = sv.Tracks, sv.Avoid, sv.Usage
	return nil
}

// plan is a solve's outcome.
type plan struct {
	// flows are the Mbps each swarm draws at each hub.
	flows map[fleet.SwarmID]map[geo.City]float64
	// supply is the Mbps each hub's relays send, each swarm's flows cut to
	// what covers its need.
	supply map[geo.City]float64
	keep   map[fleet.RelayID]bool
	// viewers are the swarms' viewers the plan was made for.
	viewers map[fleet.SwarmID]float64
	// buys are the nodes the plan buys, listed until the next solve.
	buys []fleet.Buy
	// buyHubs are the hubs of buys.
	buyHubs map[geo.City]bool
}

func (c *Controller) Step(ctx context.Context, env fleet.Env) (*fleet.Desired, error) {
	c.viewer.MaxCommitment = max(c.Horizon, c.Lease, time.Hour)
	v, err := c.viewer.View(ctx, env)
	if err != nil {
		return nil, err
	}
	now := env.Now()
	c.observe(v, now)
	c.shun(v, now)
	if c.Lease > 0 && c.leaseDue(v, now) {
		lp, err := c.leaseSolve(ctx, env, v, now)
		if err != nil {
			return nil, err
		}
		c.lease = lp
	}
	if c.plan == nil || now.Sub(c.solvedAt) >= c.SolveEvery || c.outgrown(v) {
		p, err := c.solve(ctx, env, v)
		if err != nil {
			return nil, err
		}
		c.plan, c.solvedAt = p, now
		if c.Lease > 0 {
			c.usage.add(now, p.supply, c.Lease)
		}
	}
	return c.apply(now, v), nil
}

// solver finds the HiGHS binary.
func (c *Controller) solver() error {
	if c.Highs == "" {
		p, err := highs.Find()
		if err != nil {
			return err
		}
		c.Highs = p
	}
	return nil
}

// assigned are the serving relays each swarm is on, its ingress aside.
func assigned(v *fleet.View) map[fleet.SwarmID]map[fleet.RelayID]bool {
	out := map[fleet.SwarmID]map[fleet.RelayID]bool{}
	for i := range v.Telemetry.Swarms {
		s := &v.Telemetry.Swarms[i]
		for _, id := range s.Relays {
			if r := v.Relays[id]; r != nil && r.Serving && (s.Ingress == nil || *s.Ingress != id) {
				if out[s.ID] == nil {
					out[s.ID] = map[fleet.RelayID]bool{}
				}
				out[s.ID][id] = true
			}
		}
	}
	return out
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
			c.tracks[s.ID] = &track{N: n, At: now, Share: c.RelayShare}
			continue
		}
		if dt := now.Sub(t.At).Minutes(); dt > 0 {
			t.Slope = 0.5*t.Slope + 0.5*(n-t.N)/dt
		}
		t.N, t.At = n, now
		if eg := s.EgressMbps(); eg > 0 && n > 0 && s.BitrateMbps > 0 {
			obs, saturated := 0.0, false
			for _, e := range s.Egress {
				if r := v.Relays[e.Relay]; r != nil {
					obs += e.Mbps * c.eta(r.Place, viewerWeights(s))
					saturated = saturated || (r.CapacityMbps > 0 && r.EgressMbps >= 0.9*r.CapacityMbps)
				}
			}
			obs /= n * s.BitrateMbps
			// A saturated relay shows what it could give, not what the
			// swarm needs.
			next := 0.8*t.Share + 0.2*min(1, obs)
			if !saturated || next > t.Share {
				t.Share = next
			}
		}
	}
	for id := range c.tracks {
		if !live[id] {
			delete(c.tracks, id)
		}
	}
}

// counts is whether a relay's capacity counts: it serves, or it may still
// start, within its lead time's p95 and Grace of its order; a cancelled
// one until Wind before it ends.
func (c *Controller) counts(r *fleet.RelayView, now time.Time) bool {
	if r.Uncataloged {
		return false
	}
	if c.runsOut(r, now) {
		return r.Serving && now.Before(r.PaidThrough.Add(-c.Wind))
	}
	if r.State != cloud.StateProvisioning && r.State != cloud.StateRunning {
		return false
	}
	if r.Serving {
		return true
	}
	lead := c.LeadTime[r.Plan.Kind]
	if r.Offering != nil && r.Offering.Offer.LeadTime.P95 > 0 {
		lead = r.Offering.Offer.LeadTime.P95
	}
	return now.Before(r.CreatedAt.Add(lead + c.Grace))
}

// stalled is whether a provisioning, running or unknown relay stopped counting.
func (c *Controller) stalled(r *fleet.RelayView, now time.Time) bool {
	if r.Uncataloged {
		return false
	}
	if r.State == cloud.StateUnknown {
		lead := c.LeadTime[r.Plan.Kind]
		if r.Offering != nil && r.Offering.Offer.LeadTime.P95 > 0 {
			lead = r.Offering.Offer.LeadTime.P95
		}
		return !now.Before(r.CreatedAt.Add(lead + c.Grace))
	}
	return (r.State == cloud.StateProvisioning || r.State == cloud.StateRunning) && !c.counts(r, now)
}

// shun avoids the locations of the stalled relays, but where a relay
// ordered since serves: a lead time's tail stalls one in a working location.
func (c *Controller) shun(v *fleet.View, now time.Time) {
	type at struct{ account, location string }
	served := map[at]time.Time{}
	for _, r := range v.Relays {
		if k := (at{r.ID.Account, r.Location}); r.Serving && r.CreatedAt.After(served[k]) {
			served[k] = r.CreatedAt
		}
	}
	for _, id := range sortedRelays(v.Relays) {
		r := v.Relays[id]
		if !c.stalled(r, now) {
			continue
		}
		if t, ok := served[at{id.Account, r.Location}]; ok && !t.Before(r.CreatedAt) {
			continue
		}
		if c.avoid[id.Account] == nil {
			c.avoid[id.Account] = map[string]time.Time{}
		}
		c.avoid[id.Account][r.Location] = now.Add(c.Avoid)
	}
	for a, locs := range c.avoid {
		for l, until := range locs {
			if !now.Before(until) {
				delete(locs, l)
			}
		}
		if len(locs) == 0 {
			delete(c.avoid, a)
		}
	}
}

// avoided is whether an offer's location is avoided.
func (c *Controller) avoided(o *fleet.Offering, now time.Time) bool {
	until, ok := c.avoid[o.Account][o.Offer.Location]
	return ok && now.Before(until)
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

// viewerWeights are a swarm's viewers by their hub.
func viewerWeights(s *fleet.SwarmReport) map[geo.City]float64 {
	w := map[geo.City]float64{}
	for _, pc := range s.Viewers {
		w[pc.Place.Hub] += float64(pc.N)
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
	// egress is the relay egress its viewers are expected to draw: its
	// need without Headroom.
	egress float64
}

// hub is a city's relays and offers.
type hub struct {
	city   geo.City
	place  geo.Place
	relays []*fleet.RelayView
	offers []*fleet.Offering
}

func (c *Controller) solve(ctx context.Context, env fleet.Env, v *fleet.View) (*plan, error) {
	if err := c.solver(); err != nil {
		return nil, err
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
		if r := v.Relays[id]; c.counts(r, now) {
			h := hubOf(r.Place)
			h.relays = append(h.relays, r)
		}
	}
	// A hub's offers are its cheapest per Mbps without traffic, any and of
	// 1000 Mbps or more, in each traffic pool: traffic is priced apart.
	type slot struct {
		city geo.City
		pool string
	}
	best := map[slot][2]*fleet.Offering{}
	perMbps := map[*fleet.Offering]float64{}
	for _, o := range v.Offerings {
		if o.CapacityMbps < c.MinMbps || math.IsInf(o.PerMbps, 0) || c.avoided(o, now) || c.leaseTerm(o.Term) {
			continue
		}
		perMbps[o] = o.Cost(cloud.Month, 0) / o.CapacityMbps
		k := slot{o.Place.Hub, pool(o)}
		b := best[k]
		if b[0] == nil || perMbps[o] < perMbps[b[0]] {
			b[0] = o
		}
		if o.CapacityMbps >= 1000 && (b[1] == nil || perMbps[o] < perMbps[b[1]]) {
			b[1] = o
		}
		best[k] = b
	}
	for _, k := range slices.SortedFunc(maps.Keys(best), func(a, b slot) int {
		return cmp.Or(cmp.Compare(a.city, b.city), cmp.Compare(a.pool, b.pool))
	}) {
		h := hubOf(best[k][0].Place)
		for _, o := range best[k] {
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
	on := assigned(v)
	var swarms []*swarm
	for i := range v.Telemetry.Swarms {
		s := &v.Telemetry.Swarms[i]
		t := c.tracks[s.ID]
		n := float64(s.ViewerCount())
		w := viewerWeights(s)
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
			n += max(0, t.Slope) * c.Lookahead.Minutes()
		}
		if n < float64(c.MinViewers) && len(on[s.ID]) == 0 {
			continue
		}
		share := c.RelayShare
		if t != nil {
			share = t.Share
		}
		b := n * s.Bitrate(c.UnmeasuredMbps)
		sw := &swarm{rep: s, n: n, w: w, need: b * (share + c.Headroom), egress: b * share, current: map[geo.City]float64{}}
		if n < float64(c.MinViewers) {
			sw.need, sw.egress = 0, 0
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
		for _, id := range sortedRelays(on[s.ID]) {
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
	etas := map[sh]float64{}
	use := map[sh]highs.Var{}
	capTerms := map[geo.City][]highs.Term{}
	slotTerms := map[geo.City][]highs.Term{}
	// hubEgress and hubNeed are the expected egress and need of the swarms
	// each hub may carry.
	hubEgress, hubNeed := map[geo.City]float64{}, map[geo.City]float64{}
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
		for _, city := range cands {
			hubEgress[city] += s.egress
			hubNeed[city] += s.need
		}
		r := s.rep.Bitrate(c.UnmeasuredMbps)
		u := m.Var(0, math.Inf(1), price*60*T*c.Uncovered/r, highs.Continuous)
		cover := []highs.Term{{V: u, C: 1}}
		for _, city := range cands {
			k := sh{s, city}
			bigM := s.need / eta[city]
			f := m.Var(0, bigM, 1e-6, highs.Continuous)
			flow[k], etas[k] = f, eta[city]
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
	for i := range v.Telemetry.Swarms {
		if in := v.Telemetry.Swarms[i].Ingress; in != nil {
			ingress[*in]++
		}
	}
	floor := map[string][]highs.Term{}
	// freeTerms are each pool's egress within its own allowance, by hub;
	// free is that allowance as a mean rate.
	freeTerms, free := map[string][]highs.Term{}, map[string]float64{}
	for _, city := range cities {
		h := hubs[city]
		// The hub's flows are shared among its nodes' traffic pools, each up
		// to its nodes' capacity. A pool's share costs its overage rate on
		// the expected egress past the allowance its nodes bring filled to
		// Util, so a node bought or kept for its allowance alone earns
		// nothing; a pool's own allowance takes egress off that across its
		// hubs.
		capRow := slices.Clone(capTerms[city])
		slotRow := slices.Clone(slotTerms[city])
		byPool := map[string][]highs.Term{}
		rate, credit := map[string]float64{}, map[string]float64{}
		member := func(o *fleet.Offering, mbps float64) string {
			key := pool(o)
			if key == "" || mbps <= 0 {
				return key
			}
			allowance, r := o.Egress()
			rate[key] = max(rate[key], r)
			if a, ok := credit[key]; !ok || allowance/mbps < a {
				credit[key] = allowance / mbps
			}
			if f := o.PoolFreeMbps(); f > 0 {
				free[key] = max(free[key], f)
			}
			return key
		}
		for _, r := range h.relays {
			lo, cost := 0.0, c.keepCost(r, now, T)
			if ingress[r.ID] > 0 {
				lo = 1
			}
			if c.held(r) {
				lo, cost = 1, 0
			}
			k := m.Var(lo, 1, cost, highs.Binary)
			keep[r.ID] = k
			floor[city.Region()] = append(floor[city.Region()], highs.Term{V: k, C: 1})
			key := member(r.Offering, c.Util*r.CapacityMbps)
			byPool[key] = append(byPool[key], highs.Term{V: k, C: -max(0, c.Util*r.CapacityMbps-float64(ingress[r.ID])*5)})
			slotRow = append(slotRow, highs.Term{V: k, C: -fleet.MaxSwarms})
		}
		for _, o := range h.offers {
			n := m.Var(0, float64(c.MaxBuy), c.buyCost(o, T), highs.Integer)
			buy[o] = n
			floor[city.Region()] = append(floor[city.Region()], highs.Term{V: n, C: 1})
			key := member(o, c.Util*o.CapacityMbps)
			byPool[key] = append(byPool[key], highs.Term{V: n, C: -c.Util * o.CapacityMbps})
			slotRow = append(slotRow, highs.Term{V: n, C: -fleet.MaxSwarms})
		}
		rho := 0.0
		if hubNeed[city] > 0 {
			rho = hubEgress[city] / hubNeed[city]
		}
		for _, key := range slices.Sorted(maps.Keys(byPool)) {
			e := m.Var(0, math.Inf(1), T*rate[key]*max(0, rho-credit[key]), highs.Continuous)
			m.Row(append(byPool[key], highs.Term{V: e, C: 1}), highs.LE, 0)
			capRow = append(capRow, highs.Term{V: e, C: -1})
			if free[key] > 0 {
				f := m.Var(0, math.Inf(1), -T*rate[key], highs.Continuous)
				m.Row([]highs.Term{{V: f, C: 1}, {V: e, C: -max(0, rho-credit[key])}}, highs.LE, 0)
				freeTerms[key] = append(freeTerms[key], highs.Term{V: f, C: 1})
			}
		}
		m.Row(capRow, highs.LE, 0)
		m.Row(slotRow, highs.LE, 0)
	}
	for _, key := range slices.Sorted(maps.Keys(freeTerms)) {
		m.Row(freeTerms[key], highs.LE, free[key])
	}
	var offers []*fleet.Offering
	for _, city := range cities {
		offers = append(offers, hubs[city].offers...)
	}
	fitQuotas(&m, v, offers, buy)

	for _, region := range c.Floor {
		if len(floor[region]) > 0 {
			m.Row(floor[region], highs.GE, 1)
		}
	}

	sol, err := highs.Solve(ctx, c.Highs, &m, highs.Options{Gap: c.Gap, AbsGap: c.AbsGap, MaxNodes: c.MaxNodes})
	if err != nil {
		return nil, fmt.Errorf("milp: %w", err)
	}
	c.Solves++

	p := &plan{flows: map[fleet.SwarmID]map[geo.City]float64{}, supply: map[geo.City]float64{}, keep: map[fleet.RelayID]bool{}, viewers: map[fleet.SwarmID]float64{}}
	for _, s := range swarms {
		p.viewers[s.rep.ID] = float64(s.rep.ViewerCount())
		eta := map[geo.City]float64{}
		for _, city := range cities {
			k := sh{s, city}
			f, ok := flow[k]
			if !ok {
				continue
			}
			x := sol.Value(f)
			if z, ok := use[k]; x <= 1e-6 || ok && sol.Value(z) < 0.5 {
				continue
			}
			if p.flows[s.rep.ID] == nil {
				p.flows[s.rep.ID] = map[geo.City]float64{}
			}
			p.flows[s.rep.ID][city], eta[city] = x, etas[k]
		}
		cut := covering(p.flows[s.rep.ID], eta, s.need, cities)
		for _, city := range cities {
			p.supply[city] += cut[city]
		}
	}
	for id, k := range keep {
		p.keep[id] = sol.Value(k) > 0.5
	}
	for _, city := range cities {
		for _, o := range hubs[city].offers {
			for range int(math.Round(sol.Value(buy[o]))) {
				name := fmt.Sprintf("milp-%d-%d", now.Unix(), len(p.buys)+1)
				p.buys = append(p.buys, fleet.Buy{Account: o.Account, Spec: cloud.NodeSpec{Name: name, Location: o.Offer.Location, Plan: o.Plan.ID, Term: o.Term.Name}})
				if p.buyHubs == nil {
					p.buyHubs = map[geo.City]bool{}
				}
				p.buyHubs[city] = true
			}
		}
	}
	return p, nil
}

// fitQuotas bounds the nodes bought of offers, buy's, to what their
// accounts' quotas have left.
func fitQuotas(m *highs.Model, v *fleet.View, offers []*fleet.Offering, buy map[*fleet.Offering]highs.Var) {
	for _, a := range slices.Sorted(maps.Keys(v.Quotas)) {
		for _, q := range v.Quotas[a] {
			var row []highs.Term
			for _, o := range offers {
				if n := q.Of(o.Plan); n > 0 && o.Account == a && (q.Location == "" || q.Location == o.Offer.Location) {
					row = append(row, highs.Term{V: buy[o], C: float64(n)})
				}
			}
			if len(row) > 0 {
				m.Row(row, highs.LE, float64(max(0, q.Limit-q.Used)))
			}
		}
	}
}

// buyCost is a new node's charge over the horizon, its shortest billing
// included and its traffic aside, with a premium for the capacity its lead
// time loses.
func (c *Controller) buyCost(o *fleet.Offering, T float64) float64 {
	t := o.Term
	hours := max(T, t.Increment.Hours(), t.Commitment.Hours())
	dur := time.Duration(hours * float64(time.Hour))
	var cost float64
	if dur <= cloud.Month {
		cost = 1.1 * o.Cost(dur, 0)
	} else {
		cost = 1.1 * o.Cost(cloud.Month, 0) * hours / cloud.Month.Hours()
	}
	if cost == 0 {
		// A free node is bought only for capacity the plan uses.
		return 1e-3
	}
	return cost
}

// keepCost is what keeping a relay through the horizon adds to its bill,
// prorated past its paid time, its traffic aside.
func (c *Controller) keepCost(r *fleet.RelayView, now time.Time, T float64) float64 {
	if r.Offering == nil || math.IsInf(r.Offering.PerMbps, 0) || r.Offering.CapacityMbps <= 0 {
		return 0
	}
	end := now.Add(time.Duration(T * float64(time.Hour)))
	from := now
	if r.PaidThrough.After(now) {
		from = r.PaidThrough
	}
	if !from.Before(end) {
		return 0
	}
	return r.Offering.Cost(cloud.Month, 0) / cloud.Month.Hours() * end.Sub(from).Hours()
}

// pool is the traffic pool o's egress is priced in: none if unmetered or
// unknown, else its account's, or its location's for a location's or a
// node's pool.
func pool(o *fleet.Offering) string {
	if o == nil || !o.Offer.Traffic.Metered {
		return ""
	}
	if o.Offer.Traffic.Pool == cloud.PoolAccount {
		return o.Account
	}
	return o.Account + "/" + o.Offer.Location
}

// overageRate is what an hour at a Mbps past its pool's allowance costs on
// r; 0 if unmetered or unknown.
func overageRate(r *fleet.RelayView) float64 {
	if r.Offering == nil {
		return 0
	}
	_, rate := r.Offering.Egress()
	return rate
}

// apply keeps the relays the plan keeps or the lease plan holds, and until
// their terms' ends those it lets go and the stalled ones; routes the
// serving ones it keeps; and puts each swarm on enough relays at each hub
// of its plan. What a hub's serving relays can't take while a node boots
// there, and a swarm new since the plan, go on serving relays with room at
// the swarm's hubs, nearest its viewers first.
func (c *Controller) apply(now time.Time, v *fleet.View) *fleet.Desired {
	p := c.plan
	d := fleet.NewDesired()
	d.Buys = slices.Clone(p.buys)
	if c.lease != nil {
		d.Buys = append(d.Buys, c.lease.buys...)
	}
	byHub := map[geo.City][]*budget{}
	// booting are the hubs of the plan's buys and of the relays that count
	// but don't serve yet.
	booting := maps.Clone(p.buyHubs)
	if booting == nil {
		booting = map[geo.City]bool{}
	}
	ingress := map[fleet.RelayID]int{}
	for i := range v.Telemetry.Swarms {
		if in := v.Telemetry.Swarms[i].Ingress; in != nil {
			ingress[*in]++
		}
	}
	for _, id := range sortedRelays(v.Relays) {
		r := v.Relays[id]
		if r.State == cloud.StateFailed || (r.State == cloud.StateStopped && ingress[id] == 0) {
			continue
		}
		d.Keep[id] = true
		if r.Uncataloged {
			if r.State == cloud.StateRunning && r.Serving {
				d.Routed[id] = true
			}
			continue
		}
		if c.runsOut(r, now) {
			if c.counts(r, now) {
				d.Routed[id] = true
				byHub[r.Place.Hub] = append(byHub[r.Place.Hub], &budget{r: r, mbps: max(0, c.Util*r.CapacityMbps-float64(ingress[id])*5), slots: fleet.MaxSwarms, rate: overageRate(r)})
			}
			continue
		}
		if c.stalled(r, now) {
			if ingress[id] == 0 {
				c.letGo(d, r, now)
			}
			continue
		}
		if !r.Serving && c.counts(r, now) {
			booting[r.Place.Hub] = true
		}
		if r.State != cloud.StateRunning {
			continue
		}
		kept, planned := p.keep[id]
		staying := true
		switch {
		case ingress[id] > 0 || c.held(r):
		case c.leaseTerm(term(r)):
			// Its term is the lease plan's to end.
			staying = false
			if c.letGo(d, r, now) {
				continue
			}
		case planned && !kept:
			staying = false
			if c.letGo(d, r, now) || r.PaidThrough.Sub(now) <= 5*c.Interval() {
				continue
			}
		}
		if r.Serving {
			d.Routed[id] = true
			byHub[r.Place.Hub] = append(byHub[r.Place.Hub], &budget{r: r, mbps: max(0, c.Util*r.CapacityMbps-float64(ingress[id])*5), slots: fleet.MaxSwarms, kept: staying, rate: overageRate(r)})
		}
	}

	on := assigned(v)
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
	// better relays.
	left := make([]float64, len(ds))
	for i, d := range ds {
		left[i] = d.mbps
		for _, b := range byHub[d.city] {
			isIngress := d.s.Ingress != nil && b.r.ID == *d.s.Ingress
			if left[i] <= 1e-6 || b.mbps <= 1e-6 || (!isIngress && b.slots <= 0) || !(isIngress || on[d.s.ID][b.r.ID]) {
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
				if !want[d.s.ID][b.r.ID] && b.slots > 0 && b.mbps > 0 && b.better(pick) &&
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
	// cover is what each swarm's viewers lack, as they receive it: what a
	// booting hub's serving relays couldn't take, and the need of a swarm
	// new since the plan.
	cover := map[fleet.SwarmID]float64{}
	var spill []*fleet.SwarmReport
	for i, d := range ds {
		if left[i] <= 1e-6 || !booting[d.city] {
			continue
		}
		if _, ok := cover[d.s.ID]; !ok {
			spill = append(spill, d.s)
		}
		cover[d.s.ID] += left[i] * c.eta(geo.At(d.city), viewerWeights(d.s))
	}
	for i := range v.Telemetry.Swarms {
		s := &v.Telemetry.Swarms[i]
		if _, planned := p.viewers[s.ID]; planned || s.ViewerCount() < c.MinViewers {
			continue
		}
		share := c.RelayShare
		if t := c.tracks[s.ID]; t != nil {
			share = t.Share
		}
		spill = append(spill, s)
		cover[s.ID] = float64(s.ViewerCount()) * s.Bitrate(c.UnmeasuredMbps) * (share + c.Headroom)
	}
	slices.SortStableFunc(spill, func(a, b *fleet.SwarmReport) int { return cmp.Compare(cover[b.ID], cover[a.ID]) })
	for _, s := range spill {
		c.spill(s, cover[s.ID], v, byHub, on[s.ID], want[s.ID])
	}
	for _, id := range slices.Sorted(maps.Keys(want)) {
		if len(want[id]) > 0 {
			d.Swarms[id] = sortedRelays(want[id])
		}
	}
	return d
}

// budget is what a serving relay has left for the swarms apply puts on it.
type budget struct {
	r     *fleet.RelayView
	mbps  float64
	slots int
	kept  bool
	// rate is the relay's overage rate.
	rate float64
}

// better is whether b is a better relay to add than pick: one staying on,
// then with the cheapest traffic, then the most room.
func (b *budget) better(pick *budget) bool {
	return pick == nil || b.kept && !pick.kept || b.kept == pick.kept && (b.rate < pick.rate || b.rate == pick.rate && b.mbps > pick.mbps)
}

// spill covers what s's viewers lack, cover, from serving relays with room
// at its hubs: the HubsPerSwarm with serving relays nearest its viewers
// and those of the relays it is on. The relays carrying it take it first,
// then those it was on, then the better relays of the nearest hubs.
func (c *Controller) spill(s *fleet.SwarmReport, cover float64, v *fleet.View, byHub map[geo.City][]*budget, on, want map[fleet.RelayID]bool) {
	w := viewerWeights(s)
	eta := map[geo.City]float64{}
	hubs := slices.Sorted(maps.Keys(byHub))
	for _, city := range hubs {
		eta[city] = c.eta(geo.At(city), w)
	}
	slices.SortStableFunc(hubs, func(a, b geo.City) int { return cmp.Compare(eta[b], eta[a]) })
	its := map[geo.City]bool{}
	for _, city := range hubs[:min(len(hubs), c.HubsPerSwarm)] {
		its[city] = true
	}
	ingress := func(id fleet.RelayID) bool { return s.Ingress != nil && id == *s.Ingress }
	for _, id := range sortedRelays(v.Relays) {
		if on[id] || want[id] || ingress(id) {
			its[v.Relays[id].Place.Hub] = true
		}
	}
	hubs = slices.DeleteFunc(hubs, func(city geo.City) bool { return !its[city] })
	take := func(b *budget, slot bool) {
		x := min(cover/eta[b.r.Place.Hub], b.mbps)
		b.mbps -= x
		cover -= x * eta[b.r.Place.Hub]
		if slot {
			b.slots--
			want[b.r.ID] = true
		}
	}
	for _, city := range hubs {
		for _, b := range byHub[city] {
			switch {
			case cover <= 1e-6 || b.mbps <= 1e-6:
			case want[b.r.ID] || ingress(b.r.ID):
				take(b, false)
			case on[b.r.ID] && b.slots > 0:
				take(b, true)
			}
		}
	}
	for _, city := range hubs {
		for cover > 1e-6 {
			var pick *budget
			for _, b := range byHub[city] {
				if !want[b.r.ID] && !ingress(b.r.ID) && b.slots > 0 && b.mbps > 1e-6 && b.better(pick) {
					pick = b
				}
			}
			if pick == nil {
				break
			}
			take(pick, true)
		}
	}
}

// covering cuts a swarm's flows at each hub, which reach its viewers at
// eta, to those that cover its need: the solve leaves flows past the need
// where they cost nothing.
func covering(flows, eta map[geo.City]float64, need float64, cities []geo.City) map[geo.City]float64 {
	covered := 0.0
	for _, city := range cities {
		covered += eta[city] * flows[city]
	}
	cut := 1.0
	if covered > need {
		cut = need / covered
	}
	out := map[geo.City]float64{}
	for _, city := range cities {
		if x, ok := flows[city]; ok {
			out[city] = x * cut
		}
	}
	return out
}

// letGo lets r go at its term's end: it cancels a term with notice ahead
// of it, and leaves out of d.Keep one whose increment ends within a step
// or two, or within Wind for an increment past the horizon. It is whether
// r left d.Keep.
func (c *Controller) letGo(d *fleet.Desired, r *fleet.RelayView, now time.Time) bool {
	t := term(r)
	switch {
	case t.Notice > 0:
		if !now.Before(r.PaidThrough.Add(-t.Notice - cancelMargin)) {
			d.Cancel[r.ID] = true
		}
		return false
	case t.Increment > c.Horizon:
		if !now.Before(r.PaidThrough.Add(-c.Wind)) {
			delete(d.Keep, r.ID)
			return true
		}
		return false
	case r.PaidThrough.Sub(now) <= 2*c.Interval():
		delete(d.Keep, r.ID)
		return true
	}
	return false
}

func sortedRelays[V any](m map[fleet.RelayID]V) []fleet.RelayID {
	return slices.SortedFunc(maps.Keys(m), func(a, b fleet.RelayID) int {
		return cmp.Or(cmp.Compare(a.Account, b.Account), cmp.Compare(a.Node, b.Node))
	})
}
