// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package reconcile_test

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"maps"
	"math/rand/v2"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/reconcile"
)

// world is a fleet whose reports are its state as of its last report.
type world struct {
	now    time.Time
	ps     *cloud.Providers
	relays map[fleet.RelayID]*relay
	// swarms are the live swarms and their ingress relays.
	swarms map[fleet.SwarmID]*fleet.RelayID
	rep    *fleet.Telemetry
	calls  []string
	// fail is the error each call key returns, until removed.
	fail map[string]error
	// lost are call keys that return nil and do nothing, until removed.
	lost map[string]bool
	// strays are records of relays gone.
	strays map[fleet.RelayID]bool
	full   map[fleet.RelayID]bool
	// leftovers are by name.
	leftovers map[string]fleet.Leftover
	next      int
}

type relay struct {
	name, plan, loc string
	state           cloud.State
	createdAt       time.Time
	serving, routed bool
	locked, named   bool
	unbooted        bool
	// notice is a node that a delete cancels: it runs, serving, to its
	// term's end.
	notice bool
	swarms map[fleet.SwarmID]bool
}

func newWorld(accounts ...string) *world {
	w := &world{
		now: time.Date(2027, 1, 4, 0, 0, 0, 0, time.UTC), ps: &cloud.Providers{FX: cloud.FX{Base: "EUR"}},
		relays: map[fleet.RelayID]*relay{}, swarms: map[fleet.SwarmID]*fleet.RelayID{}, fail: map[string]error{}, full: map[fleet.RelayID]bool{},
		lost: map[string]bool{}, strays: map[fleet.RelayID]bool{}, leftovers: map[string]fleet.Leftover{},
	}
	for _, a := range accounts {
		w.ps.List = append(w.ps.List, &account{w: w, name: a})
	}
	w.report()
	return w
}

// add makes a serving, named relay.
func (w *world) add(account, name string, routed bool, swarms ...fleet.SwarmID) fleet.RelayID {
	w.next++
	id := fleet.RelayID{Account: account, Node: fmt.Sprintf("n%d", w.next)}
	r := &relay{name: name, plan: "p", loc: "l", state: cloud.StateRunning, serving: true, routed: routed, named: true, swarms: map[fleet.SwarmID]bool{}}
	for _, s := range swarms {
		r.swarms[s] = true
		if _, ok := w.swarms[s]; !ok {
			w.swarms[s] = nil
		}
	}
	w.relays[id] = r
	return id
}

func (w *world) report() {
	t := &fleet.Telemetry{AsOf: w.now}
	for _, id := range slices.SortedFunc(maps.Keys(w.relays), compareRelays) {
		r := w.relays[id]
		t.Relays = append(t.Relays, fleet.RelayReport{
			ID: id, Name: r.name, Plan: r.plan, Location: r.loc, State: r.state, CreatedAt: r.createdAt, Serving: r.serving, Routed: r.routed,
			Locked: r.locked, Named: r.named, Unbooted: r.unbooted, Swarms: slices.Sorted(maps.Keys(r.swarms)),
		})
	}
	for _, s := range slices.Sorted(maps.Keys(w.swarms)) {
		sr := fleet.SwarmReport{ID: s, Ingress: w.swarms[s]}
		for _, id := range slices.SortedFunc(maps.Keys(w.relays), compareRelays) {
			if w.relays[id].swarms[s] {
				sr.Relays = append(sr.Relays, id)
			}
		}
		t.Swarms = append(t.Swarms, sr)
	}
	t.Strays = slices.SortedFunc(maps.Keys(w.strays), compareRelays)
	for _, name := range slices.Sorted(maps.Keys(w.leftovers)) {
		t.Leftovers = append(t.Leftovers, w.leftovers[name])
	}
	w.rep = t
}

// vanish takes a relay's node away and leaves its record if it had one.
func (w *world) vanish(id fleet.RelayID) {
	if w.relays[id].routed {
		w.strays[id] = true
	}
	delete(w.relays, id)
}

func compareRelays(a, b fleet.RelayID) int {
	return cmp.Or(cmp.Compare(a.Account, b.Account), cmp.Compare(a.Node, b.Node))
}

func (w *world) Now() time.Time              { return w.now }
func (w *world) Accounts() *cloud.Providers  { return w.ps }
func (w *world) Telemetry() *fleet.Telemetry { return w.rep }
func (w *world) Swarms() fleet.SwarmControl  { return w }
func (w *world) DNS() fleet.DNS              { return w }
func (w *world) Lifecycle() fleet.Lifecycle  { return w }
func (w *world) Price() cloud.Money          { return cloud.Money{Amount: 0.01, Currency: "EUR"} }
func (w *world) Rand() *rand.Rand            { return rand.New(rand.NewPCG(1, 2)) }
func (w *world) Oracle() fleet.Oracle        { return nil }

func (w *world) call(key string) error {
	w.calls = append(w.calls, key)
	return w.fail[key]
}

func (w *world) Assign(_ context.Context, s fleet.SwarmID, id fleet.RelayID) error {
	if err := w.call(fmt.Sprintf("assign %s %s", s, id.Node)); err != nil {
		return err
	}
	r := w.relays[id]
	if r == nil {
		return cloud.ErrNotFound
	}
	if w.full[id] {
		return fleet.ErrFull
	}
	r.swarms[s] = true
	return nil
}

func (w *world) Unassign(_ context.Context, s fleet.SwarmID, id fleet.RelayID) error {
	if err := w.call(fmt.Sprintf("unassign %s %s", s, id.Node)); err != nil {
		return err
	}
	if r := w.relays[id]; r != nil {
		delete(r.swarms, s)
	}
	return nil
}

// SetRouted logs each relay's call; any of them failing or lost fails or
// loses the whole update.
func (w *world) SetRouted(_ context.Context, routed map[fleet.RelayID]bool) (map[fleet.RelayID]error, error) {
	ids := slices.SortedFunc(maps.Keys(routed), compareRelays)
	var err error
	lost := false
	for _, id := range ids {
		verb := "route"
		if !routed[id] {
			verb = "unroute"
		}
		key := verb + " " + id.Node
		if e := w.call(key); e != nil && err == nil {
			err = e
		}
		lost = lost || w.lost[key]
	}
	if err != nil || lost {
		return nil, err
	}
	var failed map[fleet.RelayID]error
	for _, id := range ids {
		stray := w.strays[id]
		delete(w.strays, id)
		switch r := w.relays[id]; {
		case r != nil:
			r.routed = routed[id]
		case routed[id] || !stray:
			if failed == nil {
				failed = map[fleet.RelayID]error{}
			}
			failed[id] = cloud.ErrNotFound
		}
	}
	return failed, nil
}

func (w *world) Unlock(_ context.Context, id fleet.RelayID) error {
	key := "unlock " + id.Node
	if err := w.call(key); err != nil || w.lost[key] {
		return err
	}
	r := w.relays[id]
	if r == nil {
		return cloud.ErrNotFound
	}
	r.locked = false
	return nil
}

// SetNamed is one call; failing or lost, it fails or loses the whole
// update.
func (w *world) SetNamed(_ context.Context, ids []fleet.RelayID) (map[fleet.RelayID]error, error) {
	key := "name"
	for _, id := range ids {
		key += " " + id.Node
	}
	if err := w.call(key); err != nil || w.lost[key] {
		return nil, err
	}
	var failed map[fleet.RelayID]error
	for _, id := range ids {
		if r := w.relays[id]; r != nil {
			r.named = true
		} else {
			if failed == nil {
				failed = map[fleet.RelayID]error{}
			}
			failed[id] = cloud.ErrNotFound
		}
	}
	return failed, nil
}

func (w *world) Forget(_ context.Context, l fleet.Leftover) error {
	key := "forget " + l.Name
	if err := w.call(key); err != nil || w.lost[key] {
		return err
	}
	delete(w.leftovers, l.Name)
	return nil
}

// account sells plan p at locations l and m.
type account struct {
	w    *world
	name string
}

func (a *account) Name() string             { return a.name }
func (a *account) Vendor() cloud.Vendor     { return cloud.Hetzner }
func (a *account) Features() cloud.Features { return cloud.Features{} }

func (a *account) Create(_ context.Context, spec cloud.NodeSpec) (*cloud.Node, error) {
	for id, r := range a.w.relays {
		if id.Account == a.name && r.name == spec.Name {
			if err := a.w.call("create " + spec.Name); err != nil {
				return nil, err
			}
			r.unbooted = false
			return &cloud.Node{ID: id.Node, Name: r.name, State: r.state}, cloud.ErrExists
		}
	}
	if err := a.w.call("create " + spec.Name); err != nil {
		return nil, err
	}
	if err := a.w.fail["offer "+spec.Plan+"@"+spec.Location]; err != nil {
		return nil, err
	}
	a.w.next++
	id := fleet.RelayID{Account: a.name, Node: fmt.Sprintf("n%d", a.w.next)}
	a.w.relays[id] = &relay{name: spec.Name, plan: spec.Plan, loc: spec.Location, state: cloud.StateProvisioning, swarms: map[fleet.SwarmID]bool{}}
	return &cloud.Node{Provider: a.name, ID: id.Node, Name: spec.Name, Plan: spec.Plan, Location: spec.Location, State: cloud.StateProvisioning,
		CreatedAt: a.w.now}, nil
}

func (a *account) Get(context.Context, string) (*cloud.Node, error) { return nil, cloud.ErrUnsupported }
func (a *account) List(context.Context) ([]*cloud.Node, error)      { return nil, cloud.ErrUnsupported }
func (a *account) Usage(context.Context) (*cloud.Usage, error)      { return nil, cloud.ErrUnsupported }
func (a *account) SetLabels(context.Context, string, map[string]string) (*cloud.Node, error) {
	return nil, cloud.ErrUnsupported
}

func (a *account) Delete(_ context.Context, node string) error {
	id := fleet.RelayID{Account: a.name, Node: node}
	if err := a.w.call("delete " + node); err != nil {
		return err
	}
	r := a.w.relays[id]
	if r == nil {
		return cloud.ErrNotFound
	}
	r.state = cloud.StateDeleting
	if !r.notice {
		r.serving, r.routed = false, false
		clear(r.swarms)
	}
	return nil
}

func (a *account) Catalog(context.Context) (*cloud.Catalog, error) {
	if err := a.w.fail["catalog "+a.name]; err != nil {
		return nil, err
	}
	month := cloud.Money{Amount: 73, Currency: "EUR"}
	term := cloud.Term{Name: "hourly", Increment: time.Hour, Rate: cloud.Money{Amount: 0.1, Currency: "EUR"}, Cap: &month}
	return &cloud.Catalog{Offers: []cloud.Offer{{Plan: "p", Location: "l", Terms: []cloud.Term{term}}, {Plan: "p", Location: "m", Terms: []cloud.Term{term}}}}, nil
}

func (a *account) Availability(context.Context) (*cloud.Availability, error) {
	return &cloud.Availability{Orderable: []cloud.PlanAt{{Plan: "p", Location: "l"}, {Plan: "p", Location: "m"}}}, nil
}

// fixed is a controller that wants d, given the step's env to want.
type fixed struct {
	want func(env fleet.Env) *fleet.Desired
	env  fleet.Env
	err  error
}

func (c *fixed) Name() string            { return "fixed" }
func (c *fixed) Interval() time.Duration { return time.Minute }
func (c *fixed) Step(_ context.Context, env fleet.Env) (*fleet.Desired, error) {
	c.env = env
	if c.err != nil {
		return nil, c.err
	}
	return c.want(env), nil
}

// keepAll keeps every relay shown and routes it, puts each live swarm on
// on, and buys buys.
func keepAll(on []fleet.RelayID, buys ...string) func(fleet.Env) *fleet.Desired {
	return func(env fleet.Env) *fleet.Desired {
		d := fleet.NewDesired()
		for _, r := range env.Telemetry().Relays {
			d.Keep[r.ID], d.Routed[r.ID] = true, true
		}
		for _, s := range env.Telemetry().Swarms {
			d.Swarms[s.ID] = on
		}
		for _, b := range buys {
			d.Buys = append(d.Buys, fleet.Buy{Account: "a", Spec: cloud.NodeSpec{Name: b, Plan: "p", Location: "l"}})
		}
		return d
	}
}

func config() reconcile.Config {
	c := reconcile.Defaults()
	c.DNSTTL, c.Backoff = time.Minute, 2*time.Minute
	return c
}

// step steps l and moves w a minute on, reporting at the minute's start.
func step(t *testing.T, l *reconcile.Loop, w *world) []string {
	t.Helper()
	w.calls = nil
	if err := l.Step(context.Background(), w); err != nil && !errors.Is(err, errStep) {
		t.Fatal(err)
	}
	w.now = w.now.Add(time.Minute)
	return w.calls
}

var errStep = errors.New("step failed")

func want(t *testing.T, at string, got []string, w ...string) {
	t.Helper()
	if !slices.Equal(got, w) {
		t.Errorf("%s: calls %q, want %q", at, got, w)
	}
}

func TestConvergesOnceAndHolds(t *testing.T) {
	w := newWorld("a")
	r1 := w.add("a", "r1", false)
	w.swarms["s1"] = nil
	w.report()
	t0 := w.now
	c := &fixed{want: keepAll([]fleet.RelayID{r1}, "b1")}
	l := &reconcile.Loop{Controller: c, Reconciler: reconcile.New(config())}
	want(t, "first", step(t, l, w), "route n1", "create b1", "assign s1 n1")
	// The reports don't show the actions yet: the controller sees them in
	// flight, and nothing is made again.
	want(t, "unreported", step(t, l, w))
	tel := c.env.Telemetry()
	if len(tel.Relays) != 2 || tel.Relays[1].Name != "b1" || !tel.Relays[1].CreatedAt.Equal(t0) || !tel.Relays[0].Routed ||
		!slices.Equal(tel.Swarms[0].Relays, []fleet.RelayID{r1}) {
		t.Errorf("in flight: %+v", tel)
	}
	w.report()
	want(t, "reported", step(t, l, w))
	// A fresh reconciler under a fresh controller makes nothing either.
	l = &reconcile.Loop{Controller: &fixed{want: keepAll([]fleet.RelayID{r1}, "b1")}, Reconciler: reconcile.New(config())}
	want(t, "restarted", step(t, l, w))
}

func TestBuys(t *testing.T) {
	for _, refusal := range []error{cloud.ErrSoldOut, cloud.ErrPriceChanged} {
		t.Run(refusal.Error(), func(t *testing.T) { testBuys(t, refusal) })
	}
}

func testBuys(t *testing.T, refusal error) {
	w := newWorld("a", "b")
	w.fail["create x"] = errors.New("timeout")
	w.fail["offer p@m"] = refusal
	var buys []fleet.Buy
	c := &fixed{want: func(env fleet.Env) *fleet.Desired {
		d := keepAll(nil)(env)
		d.Buys = buys
		return d
	}}
	l := &reconcile.Loop{Controller: c, Reconciler: reconcile.New(config())}
	buys = []fleet.Buy{
		{Account: "a", Spec: cloud.NodeSpec{Name: "x", Plan: "p", Location: "l"}},
		{Account: "b", Spec: cloud.NodeSpec{Name: "y", Plan: "p", Location: "m"}},
		{Account: "b", Spec: cloud.NodeSpec{Name: "z", Plan: "p", Location: "m"}},
	}
	// x fails and backs a off; y is refused, which backs b's offer off and
	// skips z.
	want(t, "first", step(t, l, w), "create x", "create y")
	want(t, "backed off", step(t, l, w))
	orderable := func() []cloud.PlanAt {
		av, err := c.env.Accounts().List[1].Availability(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		return av.Orderable
	}
	if got := orderable(); !slices.Equal(got, []cloud.PlanAt{{Plan: "p", Location: "l"}}) {
		t.Errorf("b's orderable %v", got)
	}
	delete(w.fail, "create x")
	want(t, "retried", step(t, l, w), "create x")
	// Its response lost, x's retry finds the name taken: done.
	w.relays[fleet.RelayID{Account: "a", Node: "lost"}] = &relay{name: "w", state: cloud.StateProvisioning, swarms: map[fleet.SwarmID]bool{}}
	buys = []fleet.Buy{{Account: "a", Spec: cloud.NodeSpec{Name: "w", Plan: "p", Location: "l"}}}
	want(t, "taken", step(t, l, w), "create w")
	want(t, "done", step(t, l, w))
	// A buy is tried until its deadline.
	w.fail["create v"] = errors.New("timeout")
	buys = []fleet.Buy{{Account: "a", Spec: cloud.NodeSpec{Name: "v", Plan: "p", Location: "l"}}}
	want(t, "v", step(t, l, w), "create v")
	w.now = w.now.Add(10 * time.Minute)
	want(t, "v again", step(t, l, w), "create v")
	w.now = w.now.Add(30 * time.Minute)
	want(t, "v past its deadline", step(t, l, w))
	w.now = w.now.Add(4 * time.Hour)
	if got := orderable(); len(got) != 2 {
		t.Errorf("b's orderable after its wait %v", got)
	}
}

func TestRetiresInOrder(t *testing.T) {
	w := newWorld("a")
	r1 := w.add("a", "r1", true, "s1")
	r2 := w.add("a", "r2", true)
	w.relays[r2].serving = false
	w.report()
	keep := true
	c := &fixed{want: func(env fleet.Env) *fleet.Desired {
		d := fleet.NewDesired()
		if keep {
			d.Keep[r1], d.Routed[r1], d.Swarms["s1"] = true, true, []fleet.RelayID{r1}
		}
		return d
	}}
	l := &reconcile.Loop{Controller: c, Reconciler: reconcile.New(config())}
	// r2 doesn't serve: it goes at once, unrouted first.
	want(t, "r2", step(t, l, w), "unroute n2", "delete n2")
	w.report()
	keep = false
	want(t, "unroute", step(t, l, w), "unroute n1", "unassign s1 n1")
	w.report()
	// Kept again before its delete, r1 stays; dropped again, it waits out the
	// TTL from the reports' unroute.
	keep = true
	want(t, "kept again", step(t, l, w), "route n1", "assign s1 n1")
	w.report()
	keep = false
	want(t, "unroute again", step(t, l, w), "unroute n1", "unassign s1 n1")
	w.report()
	want(t, "reported unrouted", step(t, l, w))
	w.report()
	want(t, "deleted", step(t, l, w), "delete n1")
	w.report()

	// A fresh reconciler finding a relay serving unrouted waits the TTL.
	w = newWorld("a")
	w.add("a", "r3", false)
	w.report()
	l = &reconcile.Loop{Controller: &fixed{want: func(fleet.Env) *fleet.Desired { return fleet.NewDesired() }}, Reconciler: reconcile.New(config())}
	want(t, "fresh", step(t, l, w))
	want(t, "fresh, a TTL on", step(t, l, w), "delete n1")
}

func TestLostActionsAgain(t *testing.T) {
	w := newWorld("a")
	r1 := w.add("a", "r1", true)
	w.swarms["s1"] = nil
	w.report()
	c := &fixed{want: keepAll([]fleet.RelayID{r1})}
	l := &reconcile.Loop{Controller: c, Reconciler: reconcile.New(config())}
	want(t, "first", step(t, l, w), "assign s1 n1")
	// The relay loses the swarm before it reports it.
	delete(w.relays[r1].swarms, "s1")
	w.report()
	for i := range 4 {
		want(t, fmt.Sprint("held ", i), step(t, l, w))
	}
	want(t, "past its deadline", step(t, l, w), "assign s1 n1")
}

func TestFailuresStayWithTheirObject(t *testing.T) {
	w := newWorld("a", "b")
	r1 := w.add("a", "r1", true)
	r2 := w.add("b", "r2", true)
	w.swarms["s1"], w.swarms["s2"] = nil, nil
	w.full[r1] = true
	w.fail["create x"] = errors.New("500")
	w.report()
	c := &fixed{want: func(env fleet.Env) *fleet.Desired {
		d := keepAll(nil)(env)
		d.Swarms["s1"] = []fleet.RelayID{r1, r2}
		d.Swarms["s2"] = []fleet.RelayID{r2}
		d.Buys = []fleet.Buy{
			{Account: "a", Spec: cloud.NodeSpec{Name: "x", Plan: "p", Location: "l"}},
			{Account: "a", Spec: cloud.NodeSpec{Name: "y", Plan: "p", Location: "l"}},
			{Account: "b", Spec: cloud.NodeSpec{Name: "z", Plan: "p", Location: "l"}},
		}
		return d
	}}
	l := &reconcile.Loop{Controller: c, Reconciler: reconcile.New(config())}
	// x's failure holds a's other buy, not b's; r1, full, holds no assign
	// but its own.
	want(t, "first", step(t, l, w), "create x", "create z", "assign s1 n1", "assign s1 n2", "assign s2 n2")
	w.report()
	// A full relay is asked again at the next step.
	want(t, "next", step(t, l, w), "assign s1 n1")
}

func TestLimitsAndFrozen(t *testing.T) {
	w := newWorld("a")
	w.add("a", "r1", true)
	w.report()
	var held []string
	cfg := config()
	cfg.MaxCreates, cfg.MaxNodes, cfg.BuyDeadline = 1, 3, 2*time.Hour
	rc := reconcile.New(cfg)
	rc.Log = func(a reconcile.Action) {
		if a.Held != "" && a.Buy != nil {
			held = append(held, fmt.Sprintf("%s %s %s", a.Kind, a.Buy.Spec.Name, a.Held))
		}
	}
	l := &reconcile.Loop{Controller: &fixed{want: keepAll(nil, "x", "y", "z")}, Reconciler: rc}
	want(t, "first", step(t, l, w), "create x")
	if !slices.Equal(held, []string{"create y MaxCreates", "create z MaxCreates"}) {
		t.Errorf("held %q", held)
	}
	w.report()
	w.now = w.now.Add(time.Hour)
	held = nil
	want(t, "an hour on", step(t, l, w), "create y")
	if !slices.Equal(held, []string{"create z MaxNodes"}) {
		t.Errorf("held %q", held)
	}

	w = newWorld("a")
	r1 := w.add("a", "r1", false)
	w.relays[r1].locked, w.relays[r1].named = true, false
	w.leftovers["x"] = fleet.Leftover{Name: "x", Node: true}
	w.swarms["s1"] = nil
	w.report()
	var would []string
	cfg = config()
	cfg.Frozen = true
	rc = reconcile.New(cfg)
	rc.Log = func(a reconcile.Action) {
		if a.Held == "frozen" {
			would = append(would, string(a.Kind))
		}
	}
	l = &reconcile.Loop{Controller: &fixed{want: keepAll([]fleet.RelayID{r1}, "x")}, Reconciler: rc}
	want(t, "frozen", step(t, l, w))
	if !slices.Equal(would, []string{"route", "name", "unlock", "forget", "create", "assign"}) {
		t.Errorf("frozen would %q", would)
	}
}

func TestMaxHourly(t *testing.T) {
	w := newWorld("a")
	w.add("a", "r1", true)
	w.report()
	cfg := config()
	cfg.MaxHourly = 0.25
	l := &reconcile.Loop{Controller: &fixed{want: keepAll(nil, "x", "y")}, Reconciler: reconcile.New(cfg)}
	// Each node is 0.1 an hour: r1 and x fit under 0.25, y doesn't.
	want(t, "first", step(t, l, w), "create x")
}

func TestFailedStepKeepsTheLastWant(t *testing.T) {
	w := newWorld("a")
	r1 := w.add("a", "r1", false)
	w.swarms["s1"] = nil
	w.report()
	c := &fixed{want: keepAll([]fleet.RelayID{r1})}
	l := &reconcile.Loop{Controller: c, Reconciler: reconcile.New(config())}
	c.err = errStep
	want(t, "nothing wanted yet", step(t, l, w))
	c.err = nil
	want(t, "wanted", step(t, l, w), "route n1", "assign s1 n1")
	w.relays[r1].routed = false
	w.report()
	c.err = errStep
	w.now = w.now.Add(10 * time.Minute)
	if got := step(t, l, w); !slices.Equal(got, []string{"route n1"}) || l.FailedSteps != 2 {
		t.Errorf("after a failed step: calls %q, %d failed", got, l.FailedSteps)
	}
}

func TestOnlyShownRelaysRetire(t *testing.T) {
	w := newWorld("a")
	w.add("a", "r1", false)
	w.report()
	c := &fixed{want: func(fleet.Env) *fleet.Desired { return fleet.NewDesired() }}
	l := &reconcile.Loop{Controller: c, Reconciler: reconcile.New(config())}
	l.Step(context.Background(), w)
	// A relay that appears after the controller's step isn't retired by it.
	w.add("a", "r2", false)
	w.report()
	c.err = errStep
	w.now = w.now.Add(time.Hour)
	if got := step(t, l, w); !slices.Contains(got, "delete n1") || slices.ContainsFunc(got, func(s string) bool { return strings.HasSuffix(s, "n2") }) {
		t.Errorf("calls %q", got)
	}
}

// TestUnroutesStrays unroutes relays whose nodes the accounts no longer
// list: an unroute lost holds until its deadline, and a failed update backs
// the DNS off.
func TestUnroutesStrays(t *testing.T) {
	w := newWorld("a")
	r1, r2 := w.add("a", "r1", true), w.add("a", "r2", true)
	w.report()
	l := &reconcile.Loop{Controller: &fixed{want: keepAll(nil)}, Reconciler: reconcile.New(config())}
	want(t, "settled", step(t, l, w))
	w.vanish(r1)
	w.lost["unroute n1"] = true
	w.report()
	want(t, "stray", step(t, l, w), "unroute n1")
	delete(w.lost, "unroute n1")
	for i := 1; i < 5; i++ {
		want(t, fmt.Sprint("held ", i), step(t, l, w))
	}
	want(t, "deadline", step(t, l, w), "unroute n1")
	w.vanish(r2)
	w.fail["unroute n2"] = errors.New("timeout")
	w.report()
	want(t, "failed", step(t, l, w), "unroute n2")
	delete(w.fail, "unroute n2")
	want(t, "backing off", step(t, l, w))
	want(t, "backed off", step(t, l, w), "unroute n2")
	w.report()
	want(t, "gone", step(t, l, w))
	if len(w.strays) != 0 {
		t.Errorf("strays left: %v", w.strays)
	}
}

// TestFailedUpdateBacksOffTheDNS holds every DNS change for the backoff
// after a failed update, a relay's that wasn't in it too, while deletes and
// assigns go on.
func TestFailedUpdateBacksOffTheDNS(t *testing.T) {
	w := newWorld("a")
	r1, r2, r3, r4 := w.add("a", "r1", false), w.add("a", "r2", false), w.add("a", "r3", false), w.add("a", "r4", false)
	w.relays[r3].serving, w.relays[r4].serving = false, false
	w.swarms["s1"] = nil
	w.report()
	desired := func(env fleet.Env) *fleet.Desired {
		d := keepAll([]fleet.RelayID{r1})(env)
		delete(d.Keep, r3)
		delete(d.Routed, r3)
		return d
	}
	l := &reconcile.Loop{Controller: &fixed{want: desired}, Reconciler: reconcile.New(config())}
	w.fail["route n2"] = errors.New("timeout")
	want(t, "failed", step(t, l, w), "route n1", "route n2", "delete n3", "assign s1 n1")
	delete(w.fail, "route n2")
	w.relays[r4].serving = true
	w.report()
	want(t, "backing off", step(t, l, w))
	want(t, "backed off", step(t, l, w), "route n1", "route n2", "route n4")
	w.report()
	want(t, "settled", step(t, l, w))
	if !w.relays[r1].routed || !w.relays[r2].routed || !w.relays[r4].routed {
		t.Errorf("routed: %v %v %v", w.relays[r1].routed, w.relays[r2].routed, w.relays[r4].routed)
	}
}

func TestUnroutesARelayBeingDeleted(t *testing.T) {
	w := newWorld("a")
	r1 := w.add("a", "r1", true)
	w.relays[r1].state = cloud.StateDeleting
	w.report()
	l := &reconcile.Loop{Controller: &fixed{want: func(fleet.Env) *fleet.Desired { return fleet.NewDesired() }}, Reconciler: reconcile.New(config())}
	want(t, "deleting", step(t, l, w), "unroute n1")
}

// TestCancelsAndServesOn: a cancelled relay is deleted without an unroute
// first, and serves on as the controller wants until its node ends.
func TestCancelsAndServesOn(t *testing.T) {
	w := newWorld("a")
	r1 := w.add("a", "r1", true)
	w.relays[r1].notice = true
	w.swarms["s1"] = nil
	w.report()
	route, swarms := true, []fleet.SwarmID{"s1"}
	c := &fixed{want: func(fleet.Env) *fleet.Desired {
		d := fleet.NewDesired()
		d.Keep[r1], d.Cancel[r1], d.Routed[r1] = true, true, route
		for _, s := range swarms {
			d.Swarms[s] = []fleet.RelayID{r1}
		}
		return d
	}}
	l := &reconcile.Loop{Controller: c, Reconciler: reconcile.New(config())}
	want(t, "cancel", step(t, l, w), "delete n1", "assign s1 n1")
	w.report()
	want(t, "cancelled", step(t, l, w))
	w.swarms["s2"] = nil
	swarms = append(swarms, "s2")
	w.report()
	want(t, "a swarm more", step(t, l, w), "assign s2 n1")
	w.report()
	route, swarms = false, nil
	want(t, "winding down", step(t, l, w), "unroute n1", "unassign s1 n1", "unassign s2 n1")
}

// astray moves a listed relay's record out of place: a stray, reported
// unrouted.
func (w *world) astray(id fleet.RelayID) {
	w.relays[id].routed = false
	w.strays[id] = true
}

// TestRoutesAnAstrayRelayAgain unroutes listed relays whose records are out
// of place, and moves the one the controller wants routed, in one update.
func TestRoutesAnAstrayRelayAgain(t *testing.T) {
	w := newWorld("a")
	r1, r2 := w.add("a", "r1", true), w.add("a", "r2", false)
	w.report()
	desired := func(env fleet.Env) *fleet.Desired {
		d := keepAll(nil)(env)
		d.Routed[r2] = false
		return d
	}
	l := &reconcile.Loop{Controller: &fixed{want: desired}, Reconciler: reconcile.New(config())}
	want(t, "settled", step(t, l, w))
	w.astray(r1)
	w.astray(r2)
	w.report()
	want(t, "astray", step(t, l, w), "route n1", "unroute n2")
	w.report()
	want(t, "moved", step(t, l, w))
	if len(w.strays) != 0 || !w.relays[r1].routed || w.relays[r2].routed {
		t.Errorf("strays %v, r1 routed %v, r2 routed %v", w.strays, w.relays[r1].routed, w.relays[r2].routed)
	}
}

// TestUnlocksKeptRelays unlocks the running relays the controller keeps
// that report locked, again after a restart locks one, and backs a failed
// unlock off.
func TestUnlocksKeptRelays(t *testing.T) {
	w := newWorld("a")
	r1, r2, r3 := w.add("a", "r1", false), w.add("a", "r2", false), w.add("a", "r3", false)
	for _, id := range []fleet.RelayID{r1, r2, r3} {
		w.relays[id].locked, w.relays[id].serving = true, false
	}
	w.relays[r3].state = cloud.StateProvisioning
	w.report()
	keep := func(fleet.Env) *fleet.Desired {
		d := fleet.NewDesired()
		d.Keep[r1], d.Keep[r3] = true, true
		return d
	}
	l := &reconcile.Loop{Controller: &fixed{want: keep}, Reconciler: reconcile.New(config())}
	// r2 isn't kept, so it goes; r3 doesn't run yet.
	want(t, "first", step(t, l, w), "delete n2", "unlock n1")
	want(t, "in flight", step(t, l, w))
	w.report()
	want(t, "unlocked", step(t, l, w))
	w.relays[r1].locked = true
	w.fail["unlock n1"] = errors.New("timeout")
	w.report()
	want(t, "restarted", step(t, l, w), "unlock n1")
	delete(w.fail, "unlock n1")
	want(t, "backing off", step(t, l, w))
	want(t, "backed off", step(t, l, w), "unlock n1")
	w.relays[r3].state = cloud.StateRunning
	w.report()
	want(t, "r3 runs", step(t, l, w), "unlock n3")
}

// TestNamesRunningRelays names every running relay without its own name in
// one update, whatever the controller wants, and backs the names off after
// a failed update.
func TestNamesRunningRelays(t *testing.T) {
	w := newWorld("a")
	r1, r2, r3 := w.add("a", "r1", false), w.add("a", "r2", false), w.add("a", "r3", false)
	w.relays[r1].named, w.relays[r2].named = false, false
	w.relays[r3].named, w.relays[r3].state, w.relays[r3].serving = false, cloud.StateProvisioning, false
	w.report()
	l := &reconcile.Loop{Controller: &fixed{want: keepAll(nil)}, Reconciler: reconcile.New(config())}
	want(t, "first", step(t, l, w), "route n1", "route n2", "name n1 n2")
	want(t, "in flight", step(t, l, w))
	w.report()
	want(t, "named", step(t, l, w))
	w.relays[r3].state = cloud.StateRunning
	w.fail["name n3"] = errors.New("timeout")
	w.report()
	want(t, "failed", step(t, l, w), "name n3")
	delete(w.fail, "name n3")
	want(t, "backing off", step(t, l, w))
	want(t, "backed off", step(t, l, w), "name n3")
	w.report()
	want(t, "settled", step(t, l, w))
}

// TestForgetsLeftovers forgets each leftover whatever the controller
// wants, holds a lost forget until its deadline, and hides those in flight
// from the controller.
func TestForgetsLeftovers(t *testing.T) {
	w := newWorld("a")
	w.add("a", "r1", true)
	w.leftovers["x"] = fleet.Leftover{Name: "x", Devices: []uint64{7}}
	w.leftovers["y"] = fleet.Leftover{Name: "y", Node: true, Records: true}
	w.lost["forget y"] = true
	w.report()
	c := &fixed{want: keepAll(nil)}
	l := &reconcile.Loop{Controller: c, Reconciler: reconcile.New(config())}
	want(t, "first", step(t, l, w), "forget x", "forget y")
	if got := c.env.Telemetry().Leftovers; len(got) != 2 {
		t.Errorf("first: the controller saw %v", got)
	}
	w.report()
	want(t, "y held", step(t, l, w))
	if got := c.env.Telemetry().Leftovers; len(got) != 0 {
		t.Errorf("held: the controller saw %v", got)
	}
	delete(w.lost, "forget y")
	for i := 2; i < 5; i++ {
		want(t, fmt.Sprint("y held ", i), step(t, l, w))
	}
	want(t, "deadline", step(t, l, w), "forget y")
	w.report()
	want(t, "gone", step(t, l, w))
}

// TestOfflineRelaysGo unroutes a running relay that stops serving whatever
// the controller wants, routes it again once it serves, and deletes one
// that stays offline for Offline: from when it last served, first ran, or
// the reconciler started.
func TestOfflineRelaysGo(t *testing.T) {
	w := newWorld("a")
	r1, r2, r3 := w.add("a", "r1", true), w.add("a", "r2", false), w.add("a", "r3", true)
	w.relays[r2].serving = false
	w.report()
	t0, c := w.now, config()
	l := &reconcile.Loop{Controller: &fixed{want: keepAll(nil)}, Reconciler: reconcile.New(c)}
	want(t, "first", step(t, l, w))
	w.relays[r1].serving, w.relays[r3].serving = false, false
	w.report()
	want(t, "offline", step(t, l, w), "unroute n1", "unroute n3")
	w.relays[r3].serving = true
	w.report()
	want(t, "r3 back", step(t, l, w), "route n3")
	w.report()
	w.now = t0.Add(c.Offline - time.Minute)
	want(t, "within Offline", step(t, l, w))
	want(t, "past Offline", step(t, l, w), "delete n1", "delete n2")

	// A fresh reconciler gives a relay offline from its start the whole
	// Offline.
	w = newWorld("a")
	w.relays[w.add("a", "r4", false)].serving = false
	w.report()
	t0 = w.now
	l = &reconcile.Loop{Controller: &fixed{want: keepAll(nil)}, Reconciler: reconcile.New(c)}
	want(t, "fresh", step(t, l, w))
	w.now = t0.Add(c.Offline - time.Minute)
	want(t, "fresh, within Offline", step(t, l, w))
	want(t, "fresh, past Offline", step(t, l, w), "delete n1")
}

func TestOfflineBootGraceAndAllOffline(t *testing.T) {
	// A newly created relay that has never served gets BootGrace before Offline
	// deletes it.
	w := newWorld("a")
	r1, r2 := w.add("a", "r1", true), w.add("a", "r2", false)
	w.relays[r2].serving = false
	w.relays[r2].createdAt = w.now
	w.report()
	t0, cfg := w.now, config()
	l := &reconcile.Loop{Controller: &fixed{want: keepAll(nil)}, Reconciler: reconcile.New(cfg)}
	want(t, "start", step(t, l, w))
	w.now = t0.Add(cfg.Offline)
	want(t, "within BootGrace", step(t, l, w))
	w.now = t0.Add(cfg.BootGrace - time.Minute)
	want(t, "just before BootGrace", step(t, l, w))
	want(t, "past BootGrace", step(t, l, w), "delete n2")

	// When >= 2 kept running relays exist and none report Serving, Offline
	// deletions are held (all_offline) rather than wiping the fleet.
	w = newWorld("a")
	r1, r2 = w.add("a", "r1", true), w.add("a", "r2", true)
	w.report()
	t0 = w.now
	var held []string
	rc := reconcile.New(cfg)
	rc.Log = func(a reconcile.Action) {
		if a.Held == "all_offline" {
			held = append(held, a.Relay.Node)
		}
	}
	l = &reconcile.Loop{Controller: &fixed{want: keepAll(nil)}, Reconciler: rc}
	want(t, "serving", step(t, l, w))
	w.relays[r1].serving, w.relays[r2].serving = false, false
	w.report()
	want(t, "all dark unroutes", step(t, l, w), "unroute n1", "unroute n2")
	w.report()
	w.now = t0.Add(cfg.Offline + time.Minute)
	want(t, "all dark holds deletes", step(t, l, w))
	if !slices.Equal(held, []string{"n1", "n2"}) {
		t.Errorf("all_offline held %v, want [n1 n2]", held)
	}
}

func TestBootsUnbootedRelays(t *testing.T) {
	w := newWorld("a")
	r1, r2 := w.add("a", "r1", false), w.add("a", "r2", false)
	for _, id := range []fleet.RelayID{r1, r2} {
		w.relays[id].state, w.relays[id].serving, w.relays[id].unbooted = cloud.StateProvisioning, false, true
	}
	w.report()
	keep := func(fleet.Env) *fleet.Desired {
		d := fleet.NewDesired()
		d.Keep[r1] = true
		return d
	}
	// Frozen holds Boot.
	cfg := config()
	cfg.Frozen = true
	var frozenBoot bool
	rc := reconcile.New(cfg)
	rc.Log = func(a reconcile.Action) {
		if a.Kind == reconcile.Boot && a.Held == "frozen" {
			frozenBoot = true
		}
	}
	l := &reconcile.Loop{Controller: &fixed{want: keep}, Reconciler: rc}
	want(t, "frozen", step(t, l, w))
	if !frozenBoot {
		t.Error("frozen did not log Boot held")
	}

	// Unfrozen boots r1 (kept) and deletes r2 (unkept) without booting r2.
	l = &reconcile.Loop{Controller: &fixed{want: keep}, Reconciler: reconcile.New(config())}
	want(t, "boot r1 only", step(t, l, w), "delete n2", "create r1")
	want(t, "in flight", step(t, l, w))
	w.report()
	want(t, "booted", step(t, l, w))
}

func TestMaxHourlyFailsClosed(t *testing.T) {
	w := newWorld("a")
	w.add("a", "r1", true)
	w.fail["catalog a"] = errors.New("500")
	w.report()
	cfg := config()
	cfg.MaxHourly = 10
	var held []string
	rc := reconcile.New(cfg)
	rc.Log = func(a reconcile.Action) {
		if a.Held != "" {
			held = append(held, a.Held)
		}
	}
	l := &reconcile.Loop{Controller: &fixed{want: keepAll(nil, "x")}, Reconciler: rc}
	want(t, "catalog down holds buy", step(t, l, w))
	if !slices.Equal(held, []string{"MaxHourly"}) {
		t.Errorf("held %v, want [MaxHourly]", held)
	}
}

func TestHeldBuysDoNotExpire(t *testing.T) {
	w := newWorld("a")
	w.report()
	cfg := config()
	cfg.Frozen = true
	cfg.BuyDeadline = 10 * time.Minute
	logged := 0
	rc := reconcile.New(cfg)
	rc.Log = func(a reconcile.Action) {
		if a.Kind == reconcile.Create && a.Held == "frozen" {
			logged++
		}
	}
	l := &reconcile.Loop{Controller: &fixed{want: keepAll(nil, "x")}, Reconciler: rc}
	want(t, "first frozen", step(t, l, w))
	w.now = w.now.Add(time.Hour)
	want(t, "past BuyDeadline frozen", step(t, l, w))
	if logged != 2 {
		t.Errorf("logged %d frozen buys, want 2", logged)
	}
}

func TestUnassignSkipsNonServing(t *testing.T) {
	w := newWorld("a")
	r1 := w.add("a", "r1", false, "s1")
	w.relays[r1].serving = false
	w.report()
	l := &reconcile.Loop{Controller: &fixed{want: keepAll(nil)}, Reconciler: reconcile.New(config())}
	want(t, "non-serving skips unassign", step(t, l, w))
	w.relays[r1].serving = true
	w.report()
	want(t, "serving unassigns", step(t, l, w), "route n1", "unassign s1 n1")
}
