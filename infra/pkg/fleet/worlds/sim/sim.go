// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package sim is a flow-level simulation of the relay fleet: vendor
// accounts on a sim clock, latency-routed DNS, swarms on relays, and the
// viewers a demand trace brings, scored in money.
package sim

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"maps"
	"math"
	"math/rand/v2"
	"slices"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/snapshots"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/demand"
	"github.com/MemeLabs/strims/infra/pkg/fleet/draw"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
	"github.com/MemeLabs/strims/infra/pkg/fleet/reconcile"
)

// Options are a run's settings beside its scenario.
type Options struct {
	Seed uint64
	// Oracle gives the controller the truth.
	Oracle bool
	// Out is a directory for the run's tables; empty writes none.
	Out string
	// Trace replaces the scenario's generated demand.
	Trace *demand.Trace
	// Reconciler is the reconciler's settings; nil is reconcile.Defaults.
	// A zero DNSTTL is the scenario's.
	Reconciler *reconcile.Config
}

// Sim is one run.
type Sim struct {
	sc    *Scenario
	seed  uint64
	opts  Options
	trace *demand.Trace
	start time.Time
	tick  time.Duration
	k     int
	now   time.Time

	snap      *cloud.Snapshot
	accounts  []*account
	byName    map[string]*account
	providers *cloud.Providers

	streams []*stream
	// records are the DNS name's records, by relay: a node's outlives it
	// until it is unrouted.
	records map[fleet.RelayID]*node
	// names are the DNS name's records at each tick, by location.
	names     [][]location
	telemetry []*fleet.Telemetry

	ctrl fleet.Controller
	// mk makes the controller anew at a restart.
	mk       func() fleet.Controller
	rc       reconcile.Config
	loop     *reconcile.Loop
	ctrlRand *rand.Rand
	every    int
	// restartAt is the controller's next restart; restarts draws them.
	restartAt time.Time
	restarts  *rand.Rand
	// faults are each action kind's fault draws.
	faults map[string]*rand.Rand
	// effects are actions' effects not yet landed, in the order made.
	effects []effect
	oracle  *oracle

	eta [][]float64
	m   metrics
	out *tables
}

// stream is a live swarm.
type stream struct {
	d  demand.Stream
	id fleet.SwarmID
	// ingress is the relay a cloud push seeds through; nil until it
	// connects.
	ingress *node
	pushAt  time.Time
	viewers map[vkey]int
	// assigned are the relays the controller put the swarm on.
	assigned map[fleet.RelayID]*node
	// supplied is each relay's share of the viewers' supply last tick.
	supplied map[fleet.RelayID]float64
	// delivered is the viewer-weighted share of the stream delivered last
	// tick.
	delivered float64
	// startup is this tick's joiners' minutes before playing.
	startup float64
	// sent is each relay's upload to the stream last tick.
	sent map[fleet.RelayID]float64
	// hs caches the holders for tick holdersAt-1; 0 is none.
	hs        []*node
	holdersAt int
}

type vkey struct {
	city  geo.City
	class demand.Class
	boot  fleet.RelayID
}

func swarmID(id int) fleet.SwarmID { return fleet.SwarmID(fmt.Sprintf("s%d", id)) }

// Run runs the controller mk makes through sc, making it anew at each
// restart.
func Run(ctx context.Context, sc *Scenario, mk func() fleet.Controller, o Options) (*Result, error) {
	s, err := newSim(sc, mk, o)
	if err != nil {
		return nil, err
	}
	return s.run(ctx)
}

func newSim(sc *Scenario, mk func() fleet.Controller, o Options) (*Sim, error) {
	ctrl := mk()
	tr := o.Trace
	if tr == nil {
		var err error
		if tr, err = demand.Generate(sc.Demand, o.Seed); err != nil {
			return nil, err
		}
	}
	var snap *cloud.Snapshot
	var err error
	if sc.Market.Snapshot == "" {
		snap, err = snapshots.Latest()
	} else {
		snap, err = snapshots.Read(sc.Market.Snapshot)
	}
	if err != nil {
		return nil, fmt.Errorf("sim: snapshot: %w", err)
	}
	s := &Sim{
		sc: sc, seed: o.Seed, opts: o, trace: tr, start: tr.Start, tick: tr.Tick, now: tr.Start,
		snap: snap, byName: map[string]*account{}, streams: make([]*stream, len(tr.Streams)), records: map[fleet.RelayID]*node{},
		ctrl: ctrl, mk: mk, ctrlRand: draw.Stream(o.Seed, "controller/"+ctrl.Name()), faults: map[string]*rand.Rand{},
		every: max(1, int((ctrl.Interval()+tr.Tick-1)/tr.Tick)),
	}
	rc := reconcile.Defaults()
	if o.Reconciler != nil {
		rc = *o.Reconciler
	}
	if rc.DNSTTL == 0 {
		rc.DNSTTL = sc.Fleet.DNSTTL
	}
	s.rc = rc
	s.loop = &reconcile.Loop{Controller: ctrl, Reconciler: reconcile.New(rc)}
	if every := sc.Fleet.RestartEvery; every > 0 {
		s.restarts = draw.Stream(o.Seed, "restart")
		s.restartAt = s.start.Add(time.Duration(draw.Exp(s.restarts, float64(every))))
	}
	s.providers = &cloud.Providers{FX: snap.FX}
	names := accountNames(snap, sc.Market.Accounts)
	if len(names) == 0 {
		return nil, fmt.Errorf("sim: no accounts")
	}
	for _, a := range snap.Accounts {
		if slices.Contains(names, a.Name) {
			acc := newAccount(s, a)
			s.accounts = append(s.accounts, acc)
			s.byName[a.Name] = acc
		}
	}
	slices.SortFunc(s.accounts, func(a, b *account) int { return cmp.Compare(a.snap.Name, b.snap.Name) })
	for _, a := range s.accounts {
		s.providers.List = append(s.providers.List, a)
	}
	for i, in := range sc.Initial {
		a, ok := s.byName[in.Account]
		if !ok {
			return nil, fmt.Errorf("sim: initial node %d: no account %q", i, in.Account)
		}
		o, ok := a.offers[cloud.PlanAt{Plan: in.Plan, Location: in.Location}]
		if !ok {
			return nil, fmt.Errorf("sim: initial node %d: no offer of %s at %s", i, in.Plan, in.Location)
		}
		term := o.Terms[0]
		if in.Term != "" {
			j := slices.IndexFunc(o.Terms, func(t cloud.Term) bool { return t.Name == in.Term })
			if j < 0 {
				return nil, fmt.Errorf("sim: initial node %d: no term %q", i, in.Term)
			}
			term = o.Terms[j]
		}
		a.next++
		n := a.add(fmt.Sprintf("%s-%d", a.snap.Name, a.next), cloud.NodeSpec{Name: fmt.Sprintf("initial-%d", i)}, o, a.plans[in.Plan], term, s.start, s.start)
		n.servingAt = s.start
		if in.Routed {
			s.records[n.id()] = n
		}
	}
	if o.Oracle {
		s.oracle = newOracle(s)
	}
	s.etaTable()
	if o.Out != "" {
		if s.out, err = newTables(o.Out); err != nil {
			return nil, err
		}
	}
	return s, nil
}

// viewerLastMile is a typical viewer's one-way last mile.
const viewerLastMile = 10 * time.Millisecond

// etaTable sets eta, how well each pair of cities' viewers carry each
// other's upload.
func (s *Sim) etaTable() {
	s.eta = make([][]float64, len(geo.Cities))
	for _, a := range geo.Cities {
		s.eta[a] = make([]float64, len(geo.Cities))
		for _, b := range geo.Cities {
			s.eta[a][b] = s.etaOf(a.RTT(b) + 2*viewerLastMile)
		}
	}
}

// etaOf is how well a path of round trip rtt carries a peer's upload.
func (s *Sim) etaOf(rtt time.Duration) float64 {
	return 1 / (1 + float64(rtt)/float64(s.sc.Swarm.EtaRTT))
}

func (s *Sim) run(ctx context.Context) (*Result, error) {
	ticks := s.trace.Ticks()
	env := &env{s: s}
	for s.k = 0; s.k <= ticks; s.k++ {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		s.now = s.start.Add(time.Duration(s.k) * s.tick)
		for _, a := range s.accounts {
			a.advance()
		}
		s.land()
		s.names = append(s.names, s.locationsNow())
		s.rehome()
		s.applyDemand()
		s.connectPushes()
		s.serve()
		s.telemetry = append(s.telemetry, s.report())
		if s.k < ticks && s.k%s.every == 0 {
			if s.restarts != nil && !s.now.Before(s.restartAt) {
				s.restart()
			}
			wall := time.Now()
			err := s.loop.Step(ctx, env)
			s.m.stepWall += time.Since(wall)
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			if err != nil && s.m.stepErr == nil {
				s.m.stepErr = fmt.Errorf("%s at %s: %w", s.ctrl.Name(), s.now.Format(time.RFC3339), err)
			}
		}
		if err := s.writeTick(); err != nil {
			return nil, err
		}
	}
	return s.finish()
}

// restart makes the controller and the reconciler anew, the controller
// with what the old one saved.
func (s *Sim) restart() {
	c := s.mk()
	if p, ok := s.ctrl.(fleet.Persistent); ok {
		if q, ok := c.(fleet.Persistent); ok {
			b, err := p.Save()
			if err == nil {
				err = q.Load(b)
			}
			if err != nil && s.m.stepErr == nil {
				s.m.stepErr = fmt.Errorf("%s restart at %s: %w", c.Name(), s.now.Format(time.RFC3339), err)
			}
		}
	}
	s.m.failedSteps += s.loop.FailedSteps
	s.ctrl = c
	s.loop = &reconcile.Loop{Controller: c, Reconciler: reconcile.New(s.rc)}
	s.record(action{kind: "restart"})
	s.restartAt = s.restartAt.Add(time.Duration(draw.Exp(s.restarts, float64(s.sc.Fleet.RestartEvery))))
}

// effect is an action's effect, landing at its time.
type effect struct {
	at time.Time
	do func()
}

// later lands do after d, at once for none.
func (s *Sim) later(d time.Duration, do func()) {
	if d <= 0 {
		do()
		return
	}
	s.effects = append(s.effects, effect{at: s.now.Add(d), do: do})
}

// land lands the effects due, in the order their actions were made.
func (s *Sim) land() {
	keep := s.effects[:0]
	for _, e := range s.effects {
		if s.now.Before(e.at) {
			keep = append(keep, e)
		} else {
			e.do()
		}
	}
	clear(s.effects[len(keep):])
	s.effects = keep
}

// errTimeout is a call that timed out, with or without its effect.
var errTimeout = errors.New("sim: the call timed out")

// fault draws a call of kind's fault from f: fail, lost, ambiguous or none.
func (s *Sim) fault(kind string, f Fault) string {
	if f.Fail+f.Lost+f.Ambiguous <= 0 {
		return ""
	}
	r := s.faults[kind]
	if r == nil {
		r = draw.Stream(s.seed, "actions/"+kind)
		s.faults[kind] = r
	}
	switch u := r.Float64(); {
	case u < f.Fail:
		return "fail"
	case u < f.Fail+f.Lost:
		return "lost"
	case u < f.Fail+f.Lost+f.Ambiguous:
		return "ambiguous"
	}
	return ""
}

// call is an action that passed its checks: recorded with its fault, its
// effect landing after f's delay unless the fault drops it.
func (s *Sim) call(a action, f Fault, do func()) error { return s.callAll(a.kind, []action{a}, f, do) }

// callAll is one call of kind making the actions as, which passed their
// checks: each recorded with the call's fault, their effect landing together
// after f's delay unless the fault drops it.
func (s *Sim) callAll(kind string, as []action, f Fault, do func()) error {
	fault := s.fault(kind, f)
	var err error
	if fault == "fail" || fault == "ambiguous" {
		err = errTimeout
	}
	for _, a := range as {
		a.fault, a.err = fault, err
		s.record(a)
	}
	if fault != "fail" && fault != "lost" {
		s.later(f.Delay, do)
	}
	return err
}

// maxAnswer is the most records Route53 answers a multivalue name with.
const maxAnswer = 8

// location is the name's records at an anchor: the relays whose locations
// are nearest it.
type location struct {
	lat, lng float64
	nodes    []*node
}

// locationsNow are the name's records by anchor, every one: none is
// health-checked, and a gone node's stays until it is unrouted.
func (s *Sim) locationsNow() []location {
	at := map[geo.Anchor]int{}
	var ls []location
	for _, id := range sortedRelays(s.records) {
		n := s.records[id]
		i, ok := at[n.anchor]
		if !ok {
			i = len(ls)
			at[n.anchor] = i
			ls = append(ls, location{lat: n.anchor.Lat, lng: n.anchor.Lng})
		}
		ls[i].nodes = append(ls[i].nodes, n)
	}
	return ls
}

// answer is what the name answered a viewer in c with at tick k: the
// records of the anchor nearest c, up to maxAnswer of them, which past
// maxAnswer rotate by city and TTL period.
func (s *Sim) answer(k int, c geo.City) []*node {
	lat, lng := c.Coords()
	var ns []*node
	best := math.Inf(1)
	for _, l := range s.names[k] {
		if d := geo.GreatCircleKm(lat, lng, l.lat, l.lng); d < best {
			ns, best = l.nodes, d
		}
	}
	if len(ns) <= maxAnswer {
		return ns
	}
	off := (int(c) + k/s.ttlTicks()) % len(ns)
	out := make([]*node, maxAnswer)
	for i := range out {
		out[i] = ns[(off+i)%len(ns)]
	}
	return out
}

func (s *Sim) ttlTicks() int { return max(1, int((s.sc.Fleet.DNSTTL+s.tick-1)/s.tick)) }

// serving are ns that serve, in order, and how many don't.
func serving(ns []*node) ([]*node, int) {
	var live []*node
	for _, n := range ns {
		if n.serving() {
			live = append(live, n)
		}
	}
	return live, len(ns) - len(live)
}

// dials is what dead addresses cost a client that tries an answer's
// addresses in a random order until one connects: the dial timeout for
// each dead one tried, dead/(live+1) of them on average.
func (s *Sim) dials(dead, live int) time.Duration {
	return time.Duration(float64(s.sc.Swarm.DialTimeout) * float64(dead) / float64(live+1))
}

// resolve is the relays a viewer in c may bootstrap through, the live
// addresses of its answer in order, and what its dead addresses cost it.
// The answer is the one cached the TTL ago; with no live address there,
// the client tries each and resolves anew. None live is stranded.
func (s *Sim) resolve(c geo.City) ([]*node, time.Duration) {
	live, dead := serving(s.answer(max(0, s.k-s.ttlTicks()), c))
	if len(live) > 0 {
		return live, s.dials(dead, len(live))
	}
	cost := time.Duration(dead) * s.sc.Swarm.DialTimeout
	live, dead = serving(s.answer(s.k, c))
	return live, cost + s.dials(dead, len(live))
}

// spread splits n evenly over m, the remainder to m's members from off
// on.
func spread(n, m, off int) []int {
	out := make([]int, m)
	for i := range out {
		out[i] = n / m
	}
	for i := range n % m {
		out[(off+i)%m]++
	}
	return out
}

func (s *Sim) node(id fleet.RelayID) *node {
	a, ok := s.byName[id.Account]
	if !ok {
		return nil
	}
	n, ok := a.nodes[id.Node]
	if !ok || n.gone() {
		return nil
	}
	return n
}

func (s *Sim) liveStreams() []*stream {
	var ls []*stream
	for _, st := range s.streams {
		if st != nil {
			ls = append(ls, st)
		}
	}
	return ls
}

// rehome moves viewers whose bootstrap relay stopped serving, and viewers
// without one, to the live relays the name answers with now.
func (s *Sim) rehome() {
	for _, st := range s.liveStreams() {
		for _, k := range sortedKeys(st.viewers) {
			if k.boot != (fleet.RelayID{}) {
				if n := s.node(k.boot); n != nil && n.serving() {
					continue
				}
			}
			live, _ := serving(s.answer(s.k, k.city))
			if len(live) == 0 {
				if k.boot != (fleet.RelayID{}) {
					st.move(k, st.viewers[k], fleet.RelayID{})
				}
				continue
			}
			n := st.viewers[k]
			for i, m := range spread(n, len(live), st.d.ID+s.k) {
				if m > 0 {
					st.move(k, m, live[i].id())
				}
			}
		}
	}
}

// move moves n of k's viewers to the bootstrap relay to.
func (st *stream) move(k vkey, n int, to fleet.RelayID) {
	if st.viewers[k] -= n; st.viewers[k] <= 0 {
		delete(st.viewers, k)
	}
	k.boot = to
	st.viewers[k] += n
}

func compareVkeys(a, b vkey) int {
	return cmp.Or(cmp.Compare(a.city, b.city), cmp.Compare(a.class.Access, b.class.Access), cmp.Compare(a.class.Client, b.class.Client),
		cmp.Compare(a.boot.Account, b.boot.Account), cmp.Compare(a.boot.Node, b.boot.Node))
}

func sortedKeys(m map[vkey]int) []vkey {
	ks := make([]vkey, 0, len(m))
	for k := range m {
		ks = append(ks, k)
	}
	slices.SortFunc(ks, compareVkeys)
	return ks
}

func compareRelays(a, b fleet.RelayID) int {
	return cmp.Or(cmp.Compare(a.Account, b.Account), cmp.Compare(a.Node, b.Node))
}

// applyDemand starts streams, applies the tick's leaves and joins, and
// ends streams.
func (s *Sim) applyDemand() {
	for i := range s.trace.Streams {
		d := s.trace.Streams[i]
		if d.Start == s.k && s.streams[i] == nil {
			s.streams[i] = &stream{
				d: d, id: swarmID(d.ID), viewers: map[vkey]int{}, assigned: map[fleet.RelayID]*node{},
				supplied: map[fleet.RelayID]float64{}, delivered: 1, pushAt: s.now,
			}
		}
	}
	if s.k >= len(s.trace.Steps) {
		return
	}
	step := s.trace.Steps[s.k]
	for _, c := range step.Leaves {
		if st := s.streams[c.Stream]; st != nil {
			st.leave(c.City, c.Class, c.N)
		}
	}
	for _, c := range step.Joins {
		st := s.streams[c.Stream]
		if st == nil {
			continue
		}
		boots, dial := s.resolve(c.City)
		k := vkey{city: c.City, class: c.Class}
		if len(boots) == 0 {
			st.viewers[k] += c.N
			continue
		}
		for i, n := range spread(c.N, len(boots), st.d.ID+s.k) {
			if n > 0 {
				k.boot = boots[i].id()
				s.startup(st, demand.Count{Cohort: c.Cohort, N: n}, boots[i], dial)
				st.viewers[k] += n
			}
		}
	}
	for i, st := range s.streams {
		if st != nil && st.d.End <= s.k {
			for _, n := range st.assigned {
				delete(n.swarms, st.id)
			}
			s.streams[i] = nil
		}
	}
}

// leave takes n viewers of a city and class from their bootstrap
// relays' cohorts, in proportion, largest remainders first.
func (st *stream) leave(c geo.City, cl demand.Class, n int) {
	var ks []vkey
	total := 0
	for k, v := range st.viewers {
		if k.city == c && k.class == cl {
			ks = append(ks, k)
			total += v
		}
	}
	slices.SortFunc(ks, compareVkeys)
	if total == 0 {
		return
	}
	n = min(n, total)
	take := make([]int, len(ks))
	rem := make([]float64, len(ks))
	left := n
	for i, k := range ks {
		exact := float64(n) * float64(st.viewers[k]) / float64(total)
		take[i] = int(exact)
		rem[i] = exact - float64(take[i])
		left -= take[i]
	}
	order := make([]int, len(ks))
	for i := range order {
		order[i] = i
	}
	slices.SortStableFunc(order, func(a, b int) int { return cmp.Compare(rem[b], rem[a]) })
	for _, i := range order {
		if left == 0 {
			break
		}
		if take[i] < st.viewers[ks[i]] {
			take[i]++
			left--
		}
	}
	for i, k := range ks {
		if st.viewers[k] -= take[i]; st.viewers[k] <= 0 {
			delete(st.viewers, k)
		}
	}
}

// connectPushes drops cloud pushes whose ingress stopped serving, and
// connects those without one to the first live relay the name answers the
// streamer's city with.
func (s *Sim) connectPushes() {
	for _, st := range s.liveStreams() {
		if st.d.Ingress != demand.CloudIngress {
			continue
		}
		if st.ingress != nil && !st.ingress.serving() {
			s.dropPush(st)
		}
		if st.ingress != nil || s.now.Before(st.pushAt) {
			continue
		}
		live, _ := s.resolve(st.d.Home)
		if len(live) == 0 {
			continue
		}
		st.ingress, st.holdersAt = live[0], 0
	}
}

// stopRelay takes a relay that stops serving out of its swarms and pushes;
// its DNS records stay until it is unrouted.
func (s *Sim) stopRelay(n *node) {
	for _, st := range s.liveStreams() {
		delete(st.assigned, n.id())
		st.holdersAt = 0
		if st.ingress == n {
			s.dropPush(st)
		}
	}
	clear(n.swarms)
}

// dropPush drops st's push, which reconnects after the streamer's wait.
func (s *Sim) dropPush(st *stream) {
	st.ingress, st.holdersAt = nil, 0
	st.pushAt = s.now.Add(s.sc.Swarm.PushReconnect)
	s.m.ingressDrops++
}

// startup records how long a cohort of joiners took to play.
func (s *Sim) startup(st *stream, c demand.Count, boot *node, dial time.Duration) {
	sw := s.sc.Swarm
	vp := geo.At(c.City)
	lm := 2 * c.Class.Access.LastMile()
	rtt := func(p geo.Place) time.Duration { return vp.RTT(p) + lm }
	d := 50*time.Millisecond + dial + 3*rtt(boot.place)
	holders := s.holders(st)
	if slices.Contains(holders, boot) {
		d += rtt(boot.place)
	} else {
		d += sw.SearchSettle + 2*rtt(boot.place)
		var best time.Duration = -1
		for _, h := range holders {
			if r := rtt(h.place); best < 0 || r < best {
				best = r
			}
		}
		if len(st.viewers) > 0 || st.d.Ingress == demand.HomeSeed {
			home := rtt(geo.At(st.d.Home))
			if best < 0 || home < best {
				best = home
			}
		}
		if best >= 0 {
			d += 3 * best
		}
	}
	d += time.Duration(float64(sw.Buffer) / max(st.delivered, 0.05))
	d = min(d, 2*time.Minute)
	s.m.startup.add(d.Seconds(), float64(c.N))
	st.startup += float64(c.N) * d.Minutes()
}

// holders are the serving relays carrying st, the ingress first. They
// hold for a tick unless the swarm's relays change.
func (s *Sim) holders(st *stream) []*node {
	if st.holdersAt == s.k+1 {
		return st.hs
	}
	var hs []*node
	if st.ingress != nil && st.ingress.serving() {
		hs = append(hs, st.ingress)
	}
	for _, id := range sortedRelays(st.assigned) {
		if n := st.assigned[id]; n.serving() && n != st.ingress {
			hs = append(hs, n)
		}
	}
	st.hs, st.holdersAt = hs, s.k+1
	return hs
}

func sortedRelays[V any](m map[fleet.RelayID]V) []fleet.RelayID {
	ks := make([]fleet.RelayID, 0, len(m))
	for k := range m {
		ks = append(ks, k)
	}
	slices.SortFunc(ks, compareRelays)
	return ks
}

// report is the relays' telemetry at this tick.
func (s *Sim) report() *fleet.Telemetry {
	t := &fleet.Telemetry{AsOf: s.now}
	ingress := map[*node][]fleet.SwarmID{}
	for _, st := range s.liveStreams() {
		r := fleet.SwarmReport{ID: st.id, BitrateMbps: st.d.BitrateMbps}
		if st.ingress != nil {
			id := st.ingress.id()
			r.Ingress = &id
			ingress[st.ingress] = append(ingress[st.ingress], st.id)
		}
		r.Relays = sortedRelays(st.assigned)
		// A viewer no relay bootstrapped published its record to none.
		by := map[geo.City]int{}
		for k, n := range st.viewers {
			if k.boot != (fleet.RelayID{}) {
				by[k.city] += n
			}
		}
		for _, c := range slices.Sorted(maps.Keys(by)) {
			r.Viewers = append(r.Viewers, fleet.PlaceCount{Place: geo.At(c), N: by[c]})
		}
		for _, id := range sortedRelays(st.sent) {
			r.Egress = append(r.Egress, fleet.RelayRate{Relay: id, Mbps: st.sent[id]})
		}
		t.Swarms = append(t.Swarms, r)
	}
	for _, a := range s.accounts {
		for _, n := range a.live() {
			r := fleet.RelayReport{
				ID: n.id(), Name: n.n.Name, Location: n.n.Location, Plan: n.n.Plan, Term: n.n.Term, State: n.n.State, CreatedAt: n.n.CreatedAt,
				Serving: n.serving(), Routed: s.records[n.id()] != nil, Named: true, EgressMbps: n.egressMbps, Ingress: ingress[n],
			}
			r.PaidThrough, _ = a.bill.PaidThrough(n.n.ID, s.now)
			for id := range n.swarms {
				r.Swarms = append(r.Swarms, id)
			}
			slices.Sort(r.Swarms)
			t.Relays = append(t.Relays, r)
		}
	}
	for _, id := range sortedRelays(s.records) {
		if s.records[id].gone() {
			t.Strays = append(t.Strays, id)
		}
	}
	return t
}

// env is the run's fleet as the reconciler sees it.
type env struct{ s *Sim }

var _ reconcile.World = (*env)(nil)

func (e *env) Now() time.Time             { return e.s.now }
func (e *env) Accounts() *cloud.Providers { return e.s.providers }
func (e *env) Rand() *rand.Rand           { return e.s.ctrlRand }
func (e *env) Swarms() fleet.SwarmControl { return e }
func (e *env) DNS() fleet.DNS             { return e }

// Lifecycle is the relays' life beside their nodes, which the run leaves
// out: a relay is named and unlocked once it serves, and leaves nothing.
func (e *env) Lifecycle() fleet.Lifecycle { return lifecycle{} }

func (e *env) Price() cloud.Money {
	return cloud.Money{Amount: e.s.sc.Price, Currency: e.s.snap.FX.Base}
}

func (e *env) Telemetry() *fleet.Telemetry {
	k := e.s.k - int((e.s.sc.Fleet.ReportDelay+e.s.tick-1)/e.s.tick)
	if k < 0 {
		return &fleet.Telemetry{}
	}
	return e.s.telemetry[k]
}

func (e *env) Oracle() fleet.Oracle {
	if e.s.oracle == nil {
		return nil
	}
	return e.s.oracle
}

func (e *env) stream(id fleet.SwarmID) *stream {
	for _, st := range e.s.liveStreams() {
		if st.id == id {
			return st
		}
	}
	return nil
}

func (e *env) Assign(_ context.Context, swarm fleet.SwarmID, relay fleet.RelayID) error {
	s := e.s
	st, n := e.stream(swarm), s.node(relay)
	var err error
	switch {
	case st == nil:
		err = fmt.Errorf("sim: no live swarm %s", swarm)
	case n == nil || n.n.State == cloud.StateDeleting || n.n.State == cloud.StateFailed:
		err = fmt.Errorf("sim: no relay %v: %w", relay, cloud.ErrNotFound)
	case n.swarms[swarm]:
		return nil
	case len(n.swarms) >= s.sc.Fleet.MaxSwarms:
		err = fleet.ErrFull
	}
	if err != nil {
		s.record(action{kind: "assign", relay: relay, swarm: swarm, err: err})
		return err
	}
	return s.call(action{kind: "assign", relay: relay, swarm: swarm}, s.sc.Actions.Assign, func() {
		st, n := e.stream(swarm), s.node(relay)
		if st == nil || n == nil || n.n.State == cloud.StateDeleting || n.n.State == cloud.StateFailed ||
			!n.swarms[swarm] && len(n.swarms) >= s.sc.Fleet.MaxSwarms {
			return
		}
		n.swarms[swarm] = true
		st.assigned[relay] = n
		st.holdersAt = 0
	})
}

func (e *env) Unassign(_ context.Context, swarm fleet.SwarmID, relay fleet.RelayID) error {
	s := e.s
	st, n := e.stream(swarm), s.node(relay)
	if st == nil || n == nil || !n.swarms[swarm] {
		return nil
	}
	return s.call(action{kind: "unassign", relay: relay, swarm: swarm}, s.sc.Actions.Unassign, func() {
		if st, n := e.stream(swarm), s.node(relay); st != nil && n != nil {
			delete(n.swarms, swarm)
			delete(st.assigned, relay)
			st.holdersAt = 0
		}
	})
}

// SetRouted is one update of the name. Relays already as asked drop out,
// and a gone node's route fails alone; the rest is one call, its records
// landing together.
func (e *env) SetRouted(_ context.Context, routed map[fleet.RelayID]bool) (map[fleet.RelayID]error, error) {
	s := e.s
	var failed map[fleet.RelayID]error
	var as []action
	for _, id := range sortedRelays(routed) {
		if !routed[id] {
			if s.records[id] != nil {
				as = append(as, action{kind: "unroute", relay: id})
			}
			continue
		}
		if n := s.node(id); n == nil || n.n.State == cloud.StateDeleting || n.n.State == cloud.StateFailed {
			err := fmt.Errorf("sim: no relay %v: %w", id, cloud.ErrNotFound)
			s.record(action{kind: "route", relay: id, err: err})
			if failed == nil {
				failed = map[fleet.RelayID]error{}
			}
			failed[id] = err
			continue
		}
		if s.records[id] == nil {
			as = append(as, action{kind: "route", relay: id})
		}
	}
	if len(as) == 0 {
		return failed, nil
	}
	return failed, s.callAll("route", as, s.sc.Actions.Route, func() {
		for _, a := range as {
			if a.kind == "unroute" {
				delete(s.records, a.relay)
			} else if n := s.node(a.relay); n != nil && n.n.State != cloud.StateDeleting && n.n.State != cloud.StateFailed {
				s.records[a.relay] = n
			}
		}
	})
}

// oracle is each stream's viewers by city at each live tick.
type oracle struct {
	s      *Sim
	counts [][][]int32
}

func newOracle(s *Sim) *oracle {
	o := &oracle{s: s, counts: make([][][]int32, len(s.trace.Streams))}
	cur := make([][]int32, len(s.trace.Streams))
	for i := range cur {
		cur[i] = make([]int32, len(geo.Cities))
	}
	for k, step := range s.trace.Steps {
		for _, c := range step.Leaves {
			cur[c.Stream][c.City] -= int32(c.N)
		}
		for _, c := range step.Joins {
			cur[c.Stream][c.City] += int32(c.N)
		}
		for i, d := range s.trace.Streams {
			if d.Start <= k && k < d.End {
				o.counts[i] = append(o.counts[i], slices.Clone(cur[i]))
			}
		}
	}
	return o
}

func (o *oracle) Viewers(at time.Time) map[fleet.SwarmID][]int {
	k := int(math.Floor(float64(at.Sub(o.s.start)) / float64(o.s.tick)))
	out := map[fleet.SwarmID][]int{}
	for i, d := range o.s.trace.Streams {
		if k < d.Start || k >= d.End {
			continue
		}
		v := make([]int, len(geo.Cities))
		for c, n := range o.counts[i][k-d.Start] {
			v[c] = int(n)
		}
		out[swarmID(d.ID)] = v
	}
	return out
}

func (o *oracle) Home(swarm fleet.SwarmID) (geo.City, bool) {
	for _, d := range o.s.trace.Streams {
		if swarmID(d.ID) == swarm {
			return d.Home, true
		}
	}
	return 0, false
}

// lifecycle is a fleet.Lifecycle with nothing to do.
type lifecycle struct{}

func (lifecycle) Unlock(context.Context, fleet.RelayID) error { return nil }
func (lifecycle) SetNamed(context.Context, []fleet.RelayID) (map[fleet.RelayID]error, error) {
	return nil, nil
}
func (lifecycle) Forget(context.Context, fleet.Leftover) error { return nil }
