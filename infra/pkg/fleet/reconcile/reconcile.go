// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package reconcile converges the fleet to what its controller wants: it
// buys, retires, routes and assigns through the fleet's levers, unlocks and
// names relays and forgets what gone ones left, and holds each action until
// the relays' reports confirm it. A running relay that doesn't serve is
// offline: unrouted whatever the controller wants, and deleted once
// offline for Config.Offline.
package reconcile

import (
	"cmp"
	"context"
	"errors"
	"maps"
	"math/rand/v2"
	"slices"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
)

// World is the fleet the reconciler observes and acts on.
type World interface {
	Now() time.Time
	Accounts() *cloud.Providers
	// Telemetry is the relays' last reports.
	Telemetry() *fleet.Telemetry
	Swarms() fleet.SwarmControl
	DNS() fleet.DNS
	Lifecycle() fleet.Lifecycle
	// Price, Rand and Oracle are the controller's, as fleet.Env gives them.
	Price() cloud.Money
	Rand() *rand.Rand
	Oracle() fleet.Oracle
}

// Config is the reconciler's settings.
type Config struct {
	// DNSTTL is the latency-routed name's TTL: a serving relay is deleted
	// once the reports have shown it unrouted for it.
	DNSTTL time.Duration
	// Deadline is how long an action waits for the reports to confirm it
	// before it may be made again.
	Deadline time.Duration
	// BuyDeadline is how long a buy is tried.
	BuyDeadline time.Duration
	// Backoff is the wait after an object's or an account's error, doubling
	// with each error after up to MaxBackoff.
	Backoff    time.Duration
	MaxBackoff time.Duration
	// Refused is the wait after an offer's create is refused, doubling up
	// to MaxRefused; the controller's accounts don't list the offer
	// meanwhile.
	Refused    time.Duration
	MaxRefused time.Duration
	// MaxNodes bounds the fleet's live nodes; 0 is no bound.
	MaxNodes int
	// MaxCreates and MaxDeletes bound the nodes created and deleted in an
	// hour; 0 is no bound.
	MaxCreates int
	MaxDeletes int
	// MaxHourly bounds the fleet's hourly price, its nodes' offers on their
	// terms (or first term) at no load, in the base currency; 0 is no
	// bound. Buys are held while any live node or the buy can't be priced.
	MaxHourly float64
	// Frozen makes no action: each it would make goes to Log.
	Frozen bool
	// Offline is how long a running relay may go without serving before
	// it's deleted whatever the controller wants: from when the reports
	// last showed it serving, first showed it running, or the reconciler
	// started. 0 keeps it.
	Offline time.Duration
	// BootGrace is how long after CreatedAt a running relay that has never
	// served is given before Offline can delete it; 0 applies Offline
	// immediately.
	BootGrace time.Duration
}

// Defaults are the settings fleetd and the sim start from; DNSTTL is the
// record's own.
func Defaults() Config {
	return Config{
		Deadline: 5 * time.Minute, BuyDeadline: 30 * time.Minute, Backoff: time.Minute, MaxBackoff: 30 * time.Minute,
		Refused: 10 * time.Minute, MaxRefused: 4 * time.Hour, Offline: 10 * time.Minute, BootGrace: 20 * time.Minute,
	}
}

// Kind is what an action does.
type Kind string

const (
	Create   Kind = "create"
	Delete   Kind = "delete"
	Assign   Kind = "assign"
	Unassign Kind = "unassign"
	Route    Kind = "route"
	Unroute  Kind = "unroute"
	Boot     Kind = "boot"
	Unlock   Kind = "unlock"
	Name     Kind = "name"
	Forget   Kind = "forget"
)

// Action is a change the reconciler made or held.
type Action struct {
	At    time.Time
	Kind  Kind
	Relay fleet.RelayID
	Swarm fleet.SwarmID
	// Buy is a create's.
	Buy *fleet.Buy
	// Leftover is a forget's.
	Leftover *fleet.Leftover
	// Held is why the action wasn't made: "frozen" or the limit's name.
	Held string
	Err  error
}

// Reconciler converges the fleet to a desired state.
type Reconciler struct {
	Config
	// Log gets each action made or held.
	Log func(Action)

	buys map[string]*buy
	// created are nodes made that the reports don't show yet.
	created map[fleet.RelayID]*made
	routes  map[fleet.RelayID]*flight
	pairs   map[pair]*flight
	deletes map[fleet.RelayID]*flight
	boots   map[fleet.RelayID]*flight
	unlocks map[fleet.RelayID]*flight
	names   map[fleet.RelayID]*flight
	// forgets are by the leftover's name.
	forgets map[string]*flight
	// unrouted are when the reports first showed relays serving unrouted
	// after routed, or at the reconciler's first step, unrouted.
	unrouted map[fleet.RelayID]time.Time
	// routed are the relays the last reports showed routed.
	routed map[fleet.RelayID]bool
	// online are when the reports last showed running relays serving, or
	// first showed them running, or the reconciler started.
	online map[fleet.RelayID]time.Time
	// served are the relays the reports have shown serving at least once.
	served  map[fleet.RelayID]bool
	started bool
	waits   map[string]*wait
	// creates and removes are when the last hour's creates and deletes
	// were made.
	creates, removes []time.Time
	accounts         map[cloud.Provider]*account
}

// New returns a reconciler with c's settings.
func New(c Config) *Reconciler {
	return &Reconciler{
		Config: c, buys: map[string]*buy{}, created: map[fleet.RelayID]*made{}, routes: map[fleet.RelayID]*flight{},
		pairs: map[pair]*flight{}, deletes: map[fleet.RelayID]*flight{}, boots: map[fleet.RelayID]*flight{}, unrouted: map[fleet.RelayID]time.Time{},
		routed: map[fleet.RelayID]bool{}, online: map[fleet.RelayID]time.Time{}, served: map[fleet.RelayID]bool{}, unlocks: map[fleet.RelayID]*flight{}, names: map[fleet.RelayID]*flight{},
		forgets: map[string]*flight{},
		waits:   map[string]*wait{}, accounts: map[cloud.Provider]*account{},
	}
}

type buyState int

const (
	trying buyState = iota
	done
	refused
	expired
)

type buy struct {
	first time.Time
	state buyState
}

type made struct {
	n  *cloud.Node
	at time.Time
}

// flight is an action made and not yet confirmed: an assign, a route, a
// delete, an unlock, a name or a forget when want, an unassign or an
// unroute when not.
type flight struct {
	want bool
	at   time.Time
}

type pair struct {
	swarm fleet.SwarmID
	relay fleet.RelayID
}

type wait struct {
	until time.Time
	d     time.Duration
}

// Loop steps a controller and reconciles the fleet to what it wants.
type Loop struct {
	Controller fleet.Controller
	Reconciler *Reconciler
	// FailedSteps counts the controller's steps that failed.
	FailedSteps int

	desired *fleet.Desired
	shown   map[fleet.RelayID]bool
}

// Step steps the controller and reconciles to what it wants. A failed step
// reconciles to what it last wanted and returns its error.
func (l *Loop) Step(ctx context.Context, w World) error {
	e := l.Reconciler.env(w)
	d, err := l.Controller.Step(ctx, e)
	if err != nil {
		l.FailedSteps++
	} else {
		l.desired, l.shown = d, e.shown
	}
	if l.desired != nil {
		if aerr := l.Reconciler.apply(ctx, w, l.desired, l.shown); aerr != nil {
			return aerr
		}
	}
	return err
}

// env is the controller's view of w: the reports with the actions in
// flight applied, and the accounts without the offers backed off.
type env struct {
	w        World
	t        *fleet.Telemetry
	accounts *fleet.Accounts
	// shown are the relays the telemetry shows.
	shown map[fleet.RelayID]bool
}

var _ fleet.Env = (*env)(nil)

func (e *env) Now() time.Time              { return e.w.Now() }
func (e *env) Accounts() *fleet.Accounts   { return e.accounts }
func (e *env) Telemetry() *fleet.Telemetry { return e.t }
func (e *env) Price() cloud.Money          { return e.w.Price() }
func (e *env) Rand() *rand.Rand            { return e.w.Rand() }
func (e *env) Oracle() fleet.Oracle        { return e.w.Oracle() }

// account is a vendor account as a controller reads it: its availability
// without the offers the reconciler backed off.
type account struct {
	p cloud.Provider
	r *Reconciler
	w World
}

func (a *account) Name() string { return a.p.Name() }

func (a *account) Catalog(ctx context.Context) (*cloud.Catalog, error) { return a.p.Catalog(ctx) }

func (a *account) Usage(ctx context.Context) (*cloud.Usage, error) { return a.p.Usage(ctx) }

func (a *account) Availability(ctx context.Context) (*cloud.Availability, error) {
	av, err := a.p.Availability(ctx)
	if err != nil {
		return nil, err
	}
	now := a.w.Now()
	var out *cloud.Availability
	for i, pa := range av.Orderable {
		if !a.r.waiting(offerKey(a.p.Name(), pa.Plan, pa.Location), now) {
			if out != nil {
				out.Orderable = append(out.Orderable, pa)
			}
			continue
		}
		if out == nil {
			c := *av
			c.Orderable = slices.Clone(av.Orderable[:i])
			out = &c
		}
	}
	if out == nil {
		return av, nil
	}
	return out, nil
}

func offerKey(account, plan, location string) string {
	return "o/" + account + "/" + plan + "@" + location
}
func accountKey(account string) string  { return "a/" + account }
func relayKey(id fleet.RelayID) string  { return "r/" + id.Account + "/" + id.Node }
func buyKey(name string) string         { return "b/" + name }
func bootKey(id fleet.RelayID) string   { return "k/" + id.Account + "/" + id.Node }
func unlockKey(id fleet.RelayID) string { return "u/" + id.Account + "/" + id.Node }
func nameKey(id fleet.RelayID) string   { return "n/" + id.Account + "/" + id.Node }
func leftoverKey(name string) string    { return "l/" + name }
func pairKey(p pair) string {
	return "s/" + string(p.swarm) + "/" + p.relay.Account + "/" + p.relay.Node
}

func (r *Reconciler) waiting(key string, now time.Time) bool {
	w := r.waits[key]
	return w != nil && now.Before(w.until)
}

// fail backs key off: first by first, then doubling up to most.
func (r *Reconciler) fail(key string, now time.Time, first, most time.Duration) {
	w := r.waits[key]
	if w == nil {
		w = &wait{d: first}
		r.waits[key] = w
	} else {
		w.d = min(2*w.d, most)
	}
	w.until = now.Add(w.d)
}

func (r *Reconciler) ok(keys ...string) {
	for _, k := range keys {
		delete(r.waits, k)
	}
}

func compareRelays(a, b fleet.RelayID) int {
	return cmp.Or(cmp.Compare(a.Account, b.Account), cmp.Compare(a.Node, b.Node))
}

func comparePairs(a, b pair) int {
	return cmp.Or(cmp.Compare(a.swarm, b.swarm), compareRelays(a.relay, b.relay))
}

// confirm drops the actions the reports confirm, or that went past their
// deadline or lost their object.
func (r *Reconciler) confirm(now time.Time, raw *fleet.Telemetry) {
	rep := map[fleet.RelayID]*fleet.RelayReport{}
	for i := range raw.Relays {
		rep[raw.Relays[i].ID] = &raw.Relays[i]
	}
	live := map[fleet.SwarmID]bool{}
	for _, s := range raw.Swarms {
		live[s.ID] = true
	}
	late := func(at time.Time) bool { return now.Sub(at) >= r.Deadline }
	for id, m := range r.created {
		if rep[id] != nil || late(m.at) {
			delete(r.created, id)
		}
	}
	stray := map[fleet.RelayID]bool{}
	for _, id := range raw.Strays {
		stray[id] = true
	}
	for id, f := range r.routes {
		rr := rep[id]
		// A stray's unroute holds while the reports list the stray.
		if late(f.at) || rr == nil && !(stray[id] && !f.want) || rr != nil && rr.Routed == f.want {
			delete(r.routes, id)
		}
	}
	for p, f := range r.pairs {
		rr := rep[p.relay]
		if rr == nil || !live[p.swarm] || slices.Contains(rr.Swarms, p.swarm) == f.want || late(f.at) || f.want && !rr.Serving {
			delete(r.pairs, p)
		}
	}
	for id, f := range r.deletes {
		if rr := rep[id]; rr == nil || rr.State == cloud.StateDeleting || late(f.at) {
			delete(r.deletes, id)
		}
	}
	for id, f := range r.boots {
		if rr := rep[id]; rr == nil || !rr.Unbooted || late(f.at) {
			delete(r.boots, id)
		}
	}
	for id, f := range r.unlocks {
		if rr := rep[id]; rr == nil || !rr.Locked || late(f.at) {
			delete(r.unlocks, id)
		}
	}
	for id, f := range r.names {
		if rr := rep[id]; rr == nil || rr.Named || late(f.at) {
			delete(r.names, id)
		}
	}
	left := map[string]bool{}
	for _, l := range raw.Leftovers {
		left[l.Name] = true
	}
	for name, f := range r.forgets {
		if !left[name] || late(f.at) {
			delete(r.forgets, name)
		}
	}
	for id := range r.unrouted {
		if rep[id] == nil {
			delete(r.unrouted, id)
		}
	}
	for id := range r.routed {
		if rep[id] == nil {
			delete(r.routed, id)
		}
	}
	for _, rr := range raw.Relays {
		if _, ok := r.unrouted[rr.ID]; rr.Routed {
			delete(r.unrouted, rr.ID)
		} else if !ok && rr.Serving && (r.routed[rr.ID] || !r.started) {
			r.unrouted[rr.ID] = now
		}
		r.routed[rr.ID] = rr.Routed
		if rr.Serving {
			r.served[rr.ID] = true
		}
		if _, ok := r.online[rr.ID]; rr.State != cloud.StateRunning {
			delete(r.online, rr.ID)
		} else if rr.Serving || !ok {
			r.online[rr.ID] = now
		}
	}
	for id := range r.online {
		if rep[id] == nil {
			delete(r.online, id)
		}
	}
	for id := range r.served {
		if rep[id] == nil {
			delete(r.served, id)
		}
	}
	r.started = true
	for k, w := range r.waits {
		if !now.Before(w.until) && !now.Before(w.until.Add(w.d)) {
			delete(r.waits, k)
		}
	}
}

// env is the controller's view of w at the step's start.
func (r *Reconciler) env(w World) *env {
	now, raw := w.Now(), w.Telemetry()
	r.confirm(now, raw)
	t := &fleet.Telemetry{AsOf: raw.AsOf, Relays: slices.Clone(raw.Relays), Swarms: slices.Clone(raw.Swarms)}
	for _, id := range raw.Strays {
		if f := r.routes[id]; f == nil || f.want {
			t.Strays = append(t.Strays, id)
		}
	}
	for _, l := range raw.Leftovers {
		if r.forgets[l.Name] == nil {
			t.Leftovers = append(t.Leftovers, l)
		}
	}
	idx := map[fleet.RelayID]int{}
	for i := range t.Relays {
		idx[t.Relays[i].ID] = i
	}
	for _, id := range slices.SortedFunc(maps.Keys(r.created), compareRelays) {
		if _, ok := idx[id]; !ok {
			n := r.created[id].n
			t.Relays = append(t.Relays, fleet.RelayReport{
				ID: id, Name: n.Name, Location: n.Location, Plan: n.Plan, Term: n.Term, State: n.State, CreatedAt: n.CreatedAt,
				PaidThrough: n.PaidThrough,
			})
		}
	}
	if len(t.Relays) > len(raw.Relays) {
		slices.SortStableFunc(t.Relays, func(a, b fleet.RelayReport) int { return compareRelays(a.ID, b.ID) })
		clear(idx)
		for i := range t.Relays {
			idx[t.Relays[i].ID] = i
		}
	}
	for id, f := range r.routes {
		if i, ok := idx[id]; ok {
			t.Relays[i].Routed = f.want
		}
	}
	for id := range r.deletes {
		if i, ok := idx[id]; ok {
			t.Relays[i].State = cloud.StateDeleting
		}
	}
	sw := map[fleet.SwarmID]int{}
	for i := range t.Swarms {
		sw[t.Swarms[i].ID] = i
	}
	for _, p := range slices.SortedFunc(maps.Keys(r.pairs), comparePairs) {
		f := r.pairs[p]
		if i, ok := idx[p.relay]; ok {
			rr := &t.Relays[i]
			if has := slices.Contains(rr.Swarms, p.swarm); has != f.want {
				if f.want {
					rr.Swarms = append(slices.Clone(rr.Swarms), p.swarm)
					slices.Sort(rr.Swarms)
				} else {
					rr.Swarms = slices.DeleteFunc(slices.Clone(rr.Swarms), func(s fleet.SwarmID) bool { return s == p.swarm })
				}
			}
		}
		if i, ok := sw[p.swarm]; ok {
			s := &t.Swarms[i]
			if has := slices.Contains(s.Relays, p.relay); has != f.want {
				if f.want {
					s.Relays = append(slices.Clone(s.Relays), p.relay)
					slices.SortFunc(s.Relays, compareRelays)
				} else {
					s.Relays = slices.DeleteFunc(slices.Clone(s.Relays), func(x fleet.RelayID) bool { return x == p.relay })
				}
			}
		}
	}
	e := &env{w: w, t: t, shown: make(map[fleet.RelayID]bool, len(t.Relays))}
	for _, rr := range t.Relays {
		e.shown[rr.ID] = true
	}
	ps := w.Accounts()
	e.accounts = &fleet.Accounts{FX: ps.FX, List: make([]fleet.Account, 0, len(ps.List))}
	for _, p := range ps.List {
		a := r.accounts[p]
		if a == nil {
			a = &account{p: p, r: r, w: w}
			r.accounts[p] = a
		}
		a.w = w
		e.accounts.List = append(e.accounts.List, a)
	}
	return e
}

// apply makes the actions that move w toward d; shown are the relays the
// controller was shown when it wanted d. It fails only when ctx ends.
func (r *Reconciler) apply(ctx context.Context, w World, d *fleet.Desired, shown map[fleet.RelayID]bool) error {
	now, raw := w.Now(), w.Telemetry()
	rep := map[fleet.RelayID]*fleet.RelayReport{}
	for i := range raw.Relays {
		rep[raw.Relays[i].ID] = &raw.Relays[i]
	}
	// Relays offline for Offline go whatever the controller wants, unless
	// every kept running relay is non-serving (a control-plane outage) or a
	// fresh relay is still within BootGrace.
	if r.Offline > 0 {
		runningKept, servingKept := 0, 0
		for id := range d.Keep {
			if rr := rep[id]; rr != nil && rr.State == cloud.StateRunning {
				runningKept++
				if rr.Serving {
					servingKept++
				}
			}
		}
		allOffline := runningKept >= 2 && servingKept == 0
		var kept fleet.Desired
		for _, id := range slices.SortedFunc(maps.Keys(d.Keep), compareRelays) {
			at, ok := r.online[id]
			rr := rep[id]
			if !ok || rr == nil || rr.State != cloud.StateRunning || rr.Serving || now.Sub(at) < r.Offline {
				continue
			}
			if r.BootGrace > 0 && !r.served[id] && !rr.CreatedAt.IsZero() && now.Before(rr.CreatedAt.Add(r.BootGrace)) {
				continue
			}
			if allOffline {
				r.log(Action{At: now, Kind: Delete, Relay: id, Held: "all_offline"})
				continue
			}
			if kept.Keep == nil {
				kept = *d
				kept.Keep = maps.Clone(d.Keep)
			}
			delete(kept.Keep, id)
		}
		if kept.Keep != nil {
			d = &kept
		}
	}
	routed := func(id fleet.RelayID) bool {
		if f := r.routes[id]; f != nil {
			return f.want
		}
		return rep[id] != nil && rep[id].Routed
	}
	ids := slices.SortedFunc(maps.Keys(shown), compareRelays)

	// The pass's DNS changes go as one update: retiring relays and strays
	// unrouted, kept relays routed or unrouted as the controller wants. A
	// stray it wants routed moves in the same update.
	dns := map[fleet.RelayID]bool{}
	for _, id := range ids {
		if !d.Keep[id] && rep[id] != nil && routed(id) {
			dns[id] = false
		}
	}
	// Strays go whatever the controller wants.
	for _, id := range raw.Strays {
		if f := r.routes[id]; f == nil || f.want {
			dns[id] = false
		}
	}
	for _, id := range ids {
		rr := rep[id]
		if !d.Keep[id] || rr == nil {
			continue
		}
		cur := routed(id)
		if on, ok := dns[id]; ok && !on {
			cur = false
		}
		switch want := d.Routed[id] && rr.Serving; {
		case want && !cur:
			dns[id] = true
		case !want && cur:
			dns[id] = false
		}
	}
	if err := r.setRouted(ctx, w, dns); err != nil {
		return err
	}

	for _, id := range ids {
		rr := rep[id]
		if rr == nil || rr.State == cloud.StateDeleting || r.deletes[id] != nil || d.Keep[id] && !d.Cancel[id] {
			continue
		}
		// A serving relay goes once the reports show it unrouted for the
		// TTL; a cancelled one serves on.
		if rr.Serving && !d.Keep[id] {
			if rr.Routed || routed(id) {
				continue
			}
			if at, ok := r.unrouted[id]; ok && now.Sub(at) < r.DNSTTL {
				continue
			}
		}
		if err := r.delete(ctx, w, id); err != nil {
			return err
		}
	}

	if err := r.lifecycle(ctx, w, d, raw); err != nil {
		return err
	}

	if err := r.buy(ctx, w, d, raw); err != nil {
		return err
	}

	ingress := map[fleet.SwarmID]fleet.RelayID{}
	live := map[fleet.SwarmID]bool{}
	for _, s := range raw.Swarms {
		live[s.ID] = true
		if s.Ingress != nil {
			ingress[s.ID] = *s.Ingress
		}
	}
	want := map[pair]bool{}
	for s, rs := range d.Swarms {
		for _, id := range rs {
			if live[s] && d.Keep[id] && rep[id] != nil && ingress[s] != id {
				want[pair{s, id}] = true
			}
		}
	}
	cur := map[pair]bool{}
	for _, rr := range raw.Relays {
		for _, s := range rr.Swarms {
			cur[pair{s, rr.ID}] = true
		}
	}
	for p, f := range r.pairs {
		cur[p] = f.want
	}
	for _, p := range slices.SortedFunc(maps.Keys(cur), comparePairs) {
		if rr := rep[p.relay]; cur[p] && !want[p] && rr != nil && rr.Serving {
			if err := r.assign(ctx, w, p, false); err != nil {
				return err
			}
		}
	}
	for _, p := range slices.SortedFunc(maps.Keys(want), comparePairs) {
		if rr := rep[p.relay]; !cur[p] && rr.Serving && (rr.State == cloud.StateRunning || rr.State == cloud.StateDeleting) {
			if err := r.assign(ctx, w, p, true); err != nil {
				return err
			}
		}
	}
	return nil
}

func (r *Reconciler) log(a Action) {
	if r.Log != nil {
		r.Log(a)
	}
}

// within is the times of ts in the hour before now.
func within(ts []time.Time, now time.Time) []time.Time {
	i := 0
	for i < len(ts) && now.Sub(ts[i]) >= time.Hour {
		i++
	}
	return ts[i:]
}

// dnsKey backs off the DNS after a failed update.
const dnsKey = "dns"

// setRouted sends the pass's DNS changes, m, as one update, but for relays
// backing off. Each relay is logged as a route or an unroute; a relay's own
// failure backs it off, and a failed update the DNS. It fails only when ctx
// ends.
func (r *Reconciler) setRouted(ctx context.Context, w World, m map[fleet.RelayID]bool) error {
	now := w.Now()
	if r.waiting(dnsKey, now) {
		return nil
	}
	send := map[fleet.RelayID]bool{}
	for id, on := range m {
		if !r.waiting(relayKey(id), now) {
			send[id] = on
		}
	}
	if len(send) == 0 {
		return nil
	}
	ids := slices.SortedFunc(maps.Keys(send), compareRelays)
	action := func(id fleet.RelayID) Action {
		a := Action{At: now, Kind: Route, Relay: id}
		if !send[id] {
			a.Kind = Unroute
		}
		return a
	}
	if r.Frozen {
		for _, id := range ids {
			a := action(id)
			a.Held = "frozen"
			r.log(a)
		}
		return nil
	}
	failed, err := w.DNS().SetRouted(ctx, send)
	for _, id := range ids {
		a := action(id)
		if a.Err = failed[id]; a.Err == nil {
			a.Err = err
		}
		r.log(a)
	}
	switch {
	case err != nil && ctx.Err() != nil:
		return ctx.Err()
	case err != nil:
		r.fail(dnsKey, now, r.Backoff, r.MaxBackoff)
		return nil
	}
	r.ok(dnsKey)
	for _, id := range ids {
		switch ferr := failed[id]; {
		case ferr == nil:
			r.ok(relayKey(id))
			r.routes[id] = &flight{want: send[id], at: now}
		case errors.Is(ferr, cloud.ErrNotFound):
		default:
			r.fail(relayKey(id), now, r.Backoff, r.MaxBackoff)
		}
	}
	return nil
}

func (r *Reconciler) delete(ctx context.Context, w World, id fleet.RelayID) error {
	now := w.Now()
	a := Action{At: now, Kind: Delete, Relay: id}
	if r.waiting(relayKey(id), now) || r.waiting(accountKey(id.Account), now) {
		return nil
	}
	r.removes = within(r.removes, now)
	switch {
	case r.Frozen:
		a.Held = "frozen"
	case r.MaxDeletes > 0 && len(r.removes) >= r.MaxDeletes:
		a.Held = "MaxDeletes"
	}
	if a.Held != "" {
		r.log(a)
		return nil
	}
	p := w.Accounts().Get(id.Account)
	if p == nil {
		return nil
	}
	err := p.Delete(ctx, id.Node)
	a.Err = err
	r.log(a)
	switch {
	case err == nil:
		r.ok(relayKey(id), accountKey(id.Account))
		r.deletes[id] = &flight{want: true, at: now}
		r.removes = append(r.removes, now)
	case ctx.Err() != nil:
		return ctx.Err()
	case errors.Is(err, cloud.ErrNotFound):
	default:
		r.fail(relayKey(id), now, r.Backoff, r.MaxBackoff)
		r.fail(accountKey(id.Account), now, r.Backoff, r.MaxBackoff)
	}
	return nil
}

func (r *Reconciler) assign(ctx context.Context, w World, p pair, on bool) error {
	now := w.Now()
	a := Action{At: now, Kind: Assign, Relay: p.relay, Swarm: p.swarm}
	if !on {
		a.Kind = Unassign
	}
	if r.waiting(pairKey(p), now) {
		return nil
	}
	if r.Frozen {
		a.Held = "frozen"
		r.log(a)
		return nil
	}
	var err error
	if on {
		err = w.Swarms().Assign(ctx, p.swarm, p.relay)
	} else {
		err = w.Swarms().Unassign(ctx, p.swarm, p.relay)
	}
	a.Err = err
	r.log(a)
	switch {
	case err == nil:
		r.ok(pairKey(p))
		r.pairs[p] = &flight{want: on, at: now}
	case ctx.Err() != nil:
		return ctx.Err()
	case errors.Is(err, cloud.ErrNotFound), errors.Is(err, fleet.ErrFull):
	default:
		r.fail(pairKey(p), now, r.Backoff, r.MaxBackoff)
	}
	return nil
}

// buy creates d's buys whose names no node has.
func (r *Reconciler) buy(ctx context.Context, w World, d *fleet.Desired, raw *fleet.Telemetry) error {
	now := w.Now()
	listed := map[string]bool{}
	for _, b := range d.Buys {
		listed[b.Spec.Name] = true
	}
	for name := range r.buys {
		if !listed[name] {
			delete(r.buys, name)
		}
	}
	if len(d.Buys) == 0 {
		return nil
	}
	taken := map[string]bool{}
	nodes := 0
	live := map[fleet.RelayID]*fleet.RelayReport{}
	for i, rr := range raw.Relays {
		if rr.Name != "" {
			taken[rr.Name] = true
		}
		live[rr.ID] = &raw.Relays[i]
	}
	for id, m := range r.created {
		taken[m.n.Name] = true
		if live[id] == nil {
			live[id] = &fleet.RelayReport{ID: id, Plan: m.n.Plan, Term: m.n.Term, Location: m.n.Location, State: m.n.State}
		}
	}
	for id, rr := range live {
		if rr.State != cloud.StateDeleting && r.deletes[id] == nil {
			nodes++
		}
	}
	var hourly float64
	var hourlyUnknown bool
	if r.MaxHourly > 0 {
		for _, id := range slices.SortedFunc(maps.Keys(live), compareRelays) {
			if rr := live[id]; rr.State != cloud.StateDeleting && r.deletes[id] == nil {
				h, ok, err := r.hourly(ctx, w, id.Account, rr.Plan, rr.Location, rr.Term)
				if err != nil {
					return err
				}
				if !ok {
					hourlyUnknown = true
				}
				hourly += h
			}
		}
	}
	for _, b := range d.Buys {
		name := b.Spec.Name
		st := r.buys[name]
		if st == nil {
			st = &buy{}
			r.buys[name] = st
		}
		if st.state != trying {
			continue
		}
		if name == "" {
			st.state = refused
			continue
		}
		if taken[name] {
			st.state = done
			continue
		}
		if !st.first.IsZero() && now.Sub(st.first) >= r.BuyDeadline {
			st.state = expired
			continue
		}
		okey := offerKey(b.Account, b.Spec.Plan, b.Spec.Location)
		if r.waiting(buyKey(name), now) || r.waiting(accountKey(b.Account), now) || r.waiting(okey, now) {
			continue
		}
		a := Action{At: now, Kind: Create, Relay: fleet.RelayID{Account: b.Account}, Buy: &b}
		r.creates = within(r.creates, now)
		var price float64
		priceOK := true
		if r.MaxHourly > 0 {
			var err error
			price, priceOK, err = r.hourly(ctx, w, b.Account, b.Spec.Plan, b.Spec.Location, b.Spec.Term)
			if err != nil {
				return err
			}
		}
		switch {
		case r.Frozen:
			a.Held = "frozen"
		case r.MaxNodes > 0 && nodes >= r.MaxNodes:
			a.Held = "MaxNodes"
		case r.MaxCreates > 0 && len(r.creates) >= r.MaxCreates:
			a.Held = "MaxCreates"
		case r.MaxHourly > 0 && (hourlyUnknown || !priceOK || hourly+price > r.MaxHourly):
			a.Held = "MaxHourly"
		}
		if a.Held != "" {
			r.log(a)
			continue
		}
		if st.first.IsZero() {
			st.first = now
		}
		p := w.Accounts().Get(b.Account)
		if p == nil {
			st.state = refused
			continue
		}
		n, err := p.Create(ctx, b.Spec)
		a.Err = err
		if n != nil {
			a.Relay.Node = n.ID
		}
		r.log(a)
		switch {
		case err == nil, errors.Is(err, cloud.ErrExists):
			st.state = done
			taken[name] = true
			if n != nil && live[fleet.RelayID{Account: b.Account, Node: n.ID}] == nil {
				r.created[fleet.RelayID{Account: b.Account, Node: n.ID}] = &made{n: n, at: now}
			}
			if err == nil {
				r.ok(buyKey(name), accountKey(b.Account), okey)
				r.creates = append(r.creates, now)
				nodes++
				hourly += price
			}
		case ctx.Err() != nil:
			return ctx.Err()
		case errors.Is(err, cloud.ErrSoldOut), errors.Is(err, cloud.ErrQuota), errors.Is(err, cloud.ErrNotFound),
			errors.Is(err, cloud.ErrPriceChanged):
			st.state = refused
			r.fail(okey, now, r.Refused, r.MaxRefused)
		default:
			r.fail(buyKey(name), now, r.Backoff, r.MaxBackoff)
			r.fail(accountKey(b.Account), now, r.Backoff, r.MaxBackoff)
		}
	}
	return nil
}

// hourly is an offer's price an hour on a term (empty is its first) at no
// load, in the base currency; ok is false where it can't be priced.
func (r *Reconciler) hourly(ctx context.Context, w World, account, plan, location, term string) (float64, bool, error) {
	ps := w.Accounts()
	p := ps.Get(account)
	if p == nil {
		return 0, false, nil
	}
	cat, err := p.Catalog(ctx)
	if err != nil {
		if ctx.Err() != nil {
			return 0, false, ctx.Err()
		}
		return 0, false, nil
	}
	for _, o := range cat.Offers {
		if o.Plan != plan || o.Location != location || len(o.Terms) == 0 {
			continue
		}
		t := o.Terms[0]
		if i := slices.IndexFunc(o.Terms, func(t cloud.Term) bool { return t.Name == term }); i >= 0 {
			t = o.Terms[i]
		}
		m, err := cloud.MonthlyCost(o, t, cloud.Load{})
		if err != nil {
			return 0, false, nil
		}
		b, err := ps.FX.Convert(m)
		if err != nil {
			return 0, false, nil
		}
		return b.Amount / cloud.Month.Hours(), true, nil
	}
	return 0, false, nil
}
