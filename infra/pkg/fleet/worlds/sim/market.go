// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"maps"
	"math"
	"math/rand/v2"
	"net/netip"
	"slices"
	"strings"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/draw"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// account is a vendor account on the sim's clock.
type account struct {
	s         *Sim
	snap      cloud.Account
	plans     map[string]cloud.Plan
	offers    map[cloud.PlanAt]cloud.Offer
	locations map[string]cloud.Location
	nodes     map[string]*node
	next      int
	bill      *cloud.Bill
	orders    map[cloud.PlanAt]int
	avail     map[cloud.PlanAt]*availability
}

var _ cloud.Provider = (*account)(nil)

// node is a vendor node and the relay on it.
type node struct {
	a     *account
	n     cloud.Node
	offer cloud.Offer
	term  cloud.Term
	plan  cloud.Plan
	place geo.Place
	// anchor is the point the DNS name answers with the node's record from.
	anchor geo.Anchor
	// capMbps is the relay's egress capacity; measured is false when the
	// plan's isn't.
	capMbps  float64
	measured bool

	runningAt time.Time
	servingAt time.Time
	failAt    time.Time
	goneAt    time.Time
	// failedAt and deletedAt are when the node failed and when it was
	// deleted, its billing stopping; zero until then.
	failedAt  time.Time
	deletedAt time.Time
	// endsAt is when a node cancelled on a term with notice stops running:
	// its paid time's end at the cancel. Zero once it has stopped, and for
	// a node deleted outright.
	endsAt time.Time

	// stuck and dark are a node an outage left never running and never
	// serving.
	stuck, dark bool

	swarms map[fleet.SwarmID]bool
	// egressMbps is the last tick's egress.
	egressMbps float64
}

func (n *node) id() fleet.RelayID { return fleet.RelayID{Account: n.a.snap.Name, Node: n.n.ID} }

// running is true while the node runs: until its end once cancelled.
func (n *node) running() bool {
	return n.n.State == cloud.StateRunning || n.n.State == cloud.StateDeleting && n.a.s.now.Before(n.endsAt)
}

// ended is true once the node failed or a delete stopped it.
func (n *node) ended() bool {
	return n.n.State == cloud.StateFailed || n.n.State == cloud.StateDeleting && !n.running()
}

// serving is true while the relay can carry swarms and bootstrap viewers.
func (n *node) serving() bool {
	return n.running() && !n.a.s.now.Before(n.servingAt) && !n.dark &&
		!n.a.outage("blackout", cloud.PlanAt{Plan: n.n.Plan, Location: n.n.Location})
}

func (n *node) gone() bool { return !n.goneAt.IsZero() && !n.a.s.now.Before(n.goneAt) }

type availability struct {
	r       *rand.Rand
	soldOut bool
	until   time.Time
}

func newAccount(s *Sim, snap cloud.Account) *account {
	a := &account{
		s: s, snap: snap,
		plans: map[string]cloud.Plan{}, offers: map[cloud.PlanAt]cloud.Offer{}, locations: map[string]cloud.Location{},
		nodes: map[string]*node{}, bill: cloud.NewBill(), orders: map[cloud.PlanAt]int{}, avail: map[cloud.PlanAt]*availability{},
	}
	for _, p := range snap.Catalog.Plans {
		a.plans[p.ID] = p
	}
	for _, o := range snap.Catalog.Offers {
		a.offers[cloud.PlanAt{Plan: o.Plan, Location: o.Location}] = o
	}
	for _, l := range snap.Catalog.Locations {
		a.locations[l.ID] = l
	}
	return a
}

func (a *account) Name() string             { return a.snap.Name }
func (a *account) Vendor() cloud.Vendor     { return a.snap.Vendor }
func (a *account) Features() cloud.Features { return a.snap.Features }

// capacity is a plan's relay egress.
func (a *account) capacity(p cloud.Plan) (float64, bool) {
	return fleet.Capacity(p, a.s.sc.Market.NICDerate, a.s.sc.Market.MbpsPerCPU)
}

// outage is whether an outage of kind holds pa now.
func (a *account) outage(kind string, pa cloud.PlanAt) bool {
	now := a.s.now
	for _, o := range a.s.sc.Market.Outages {
		if cmp.Or(o.Kind, "sold_out") == kind && o.Account == a.snap.Name && (o.Location == "" || o.Location == pa.Location) &&
			(o.Plan == "" || o.Plan == pa.Plan) && !now.Before(a.s.start.Add(o.From)) && now.Before(a.s.start.Add(o.To)) {
			return true
		}
	}
	return false
}

// errDown is a call to an account whose API is out.
var errDown = errors.New("sim: the account's API is down")

// down is the error of every call to the account while its API is out.
func (a *account) down() error {
	if a.outage("api", cloud.PlanAt{}) {
		return fmt.Errorf("%s: %w", a.snap.Name, errDown)
	}
	return nil
}

// soldOut is whether an offer can't be ordered now.
func (a *account) soldOut(pa cloud.PlanAt) bool {
	now := a.s.now
	if o, ok := a.offers[pa]; ok && !o.UnavailableAfter.IsZero() && !now.Before(o.UnavailableAfter) {
		return true
	}
	if a.outage("sold_out", pa) {
		return true
	}
	so := a.s.sc.Market.SoldOut
	if so.MeanAvailable <= 0 || so.MeanSoldOut <= 0 {
		return false
	}
	st, ok := a.avail[pa]
	if !ok {
		r := draw.Stream(a.s.seed, "market/"+a.snap.Name+"/"+pa.Plan+"/"+pa.Location)
		st = &availability{r: r, until: a.s.start.Add(time.Duration(draw.Exp(r, float64(so.MeanAvailable))))}
		a.avail[pa] = st
	}
	for !now.Before(st.until) {
		st.soldOut = !st.soldOut
		mean := so.MeanAvailable
		if st.soldOut {
			mean = so.MeanSoldOut
		}
		st.until = st.until.Add(time.Duration(draw.Exp(st.r, float64(mean))))
	}
	return st.soldOut
}

// live are the nodes not gone, by ID.
func (a *account) live() []*node {
	var ns []*node
	for _, id := range slices.Sorted(maps.Keys(a.nodes)) {
		if n := a.nodes[id]; !n.gone() {
			ns = append(ns, n)
		}
	}
	return ns
}

func (a *account) quotas() []cloud.Quota {
	qs := slices.Clone(a.snap.Availability.Quotas)
	if lim, ok := a.s.sc.Market.Instances[a.snap.Name]; ok {
		qs = append(qs, cloud.Quota{Resource: cloud.ResourceInstances, Limit: int64(lim), FromConfig: true})
	}
	for i := range qs {
		qs[i].Used = 0
		for _, n := range a.live() {
			if qs[i].Location == "" || qs[i].Location == n.n.Location {
				qs[i].Used += n.plan.Uses(qs[i].Resource)
			}
		}
	}
	return qs
}

func (a *account) Create(_ context.Context, spec cloud.NodeSpec) (_ *cloud.Node, err error) {
	s := a.s
	var fault string
	defer func() {
		if err != nil && !errors.Is(err, cloud.ErrExists) && fault != "ambiguous" {
			s.record(action{kind: "create", relay: fleet.RelayID{Account: a.snap.Name}, detail: spec.Plan + "@" + spec.Location, err: err, fault: fault})
		}
	}()
	if err := a.down(); err != nil {
		fault = "outage"
		return nil, err
	}
	pa := cloud.PlanAt{Plan: spec.Plan, Location: spec.Location}
	o, ok := a.offers[pa]
	if !ok {
		return nil, fmt.Errorf("%s: no offer of %s at %s: %w", a.snap.Name, spec.Plan, spec.Location, cloud.ErrNotFound)
	}
	term := o.Terms[0]
	if spec.Term != "" {
		i := slices.IndexFunc(o.Terms, func(t cloud.Term) bool { return t.Name == spec.Term })
		if i < 0 {
			return nil, fmt.Errorf("%s: no term %q: %w", a.snap.Name, spec.Term, cloud.ErrNotFound)
		}
		term = o.Terms[i]
	}
	for _, n := range a.live() {
		if spec.Name != "" && n.n.Name == spec.Name {
			return clone(n), cloud.ErrExists
		}
	}
	if a.soldOut(pa) {
		return nil, fmt.Errorf("%s: %s at %s: %w", a.snap.Name, spec.Plan, spec.Location, cloud.ErrSoldOut)
	}
	plan := a.plans[spec.Plan]
	for _, q := range a.quotas() {
		if (q.Location == "" || q.Location == spec.Location) && q.Used+plan.Uses(q.Resource) > q.Limit {
			return nil, fmt.Errorf("%s: %s at %q: %w", a.snap.Name, q.Resource, q.Location, cloud.ErrQuota)
		}
	}

	if fault = s.fault("create", s.sc.Actions.Create); fault == "fail" {
		return nil, fmt.Errorf("%s: %w", a.snap.Name, errTimeout)
	}
	a.next++
	id := fmt.Sprintf("%s-%d", a.snap.Name, a.next)
	idx := a.orders[pa]
	a.orders[pa]++
	lead := a.leadTime(o, plan, idx)
	n := a.add(id, spec, o, plan, term, s.now, s.now.Add(lead))
	if mtbf := s.sc.Market.MTBF; mtbf > 0 {
		r := draw.Stream(s.seed, "fail/"+id)
		n.failAt = n.runningAt.Add(time.Duration(draw.Exp(r, float64(mtbf))))
	}
	outage := ""
	if n.stuck, n.dark = a.outage("stuck", pa), a.outage("dark", pa); n.stuck || n.dark {
		outage = "outage"
	}
	if n.stuck {
		n.n.State = cloud.StateProvisioning
	}
	if fault == "ambiguous" {
		s.record(action{kind: "create", relay: n.id(), detail: spec.Plan + "@" + spec.Location, err: errTimeout, fault: fault})
		return nil, fmt.Errorf("%s: %w", a.snap.Name, errTimeout)
	}
	s.record(action{kind: "create", relay: n.id(), detail: spec.Plan + "@" + spec.Location, fault: outage})
	return clone(n), nil
}

// add makes a node that runs from runningAt.
func (a *account) add(id string, spec cloud.NodeSpec, o cloud.Offer, plan cloud.Plan, term cloud.Term, at, runningAt time.Time) *node {
	s := a.s
	loc := a.locations[o.Location]
	capMbps, measured := a.capacity(plan)
	n := &node{
		a: a, offer: o, term: term, plan: plan, place: geo.Locate(loc.Lat, loc.Lng), anchor: geo.AnchorOf(loc.Lat, loc.Lng),
		capMbps: capMbps, measured: measured,
		runningAt: runningAt, servingAt: runningAt.Add(s.sc.Fleet.Boot), swarms: map[fleet.SwarmID]bool{},
		n: cloud.Node{
			Provider: a.snap.Name, ID: id, Name: spec.Name, Location: o.Location, Plan: plan.ID, State: cloud.StateProvisioning,
			Labels: maps.Clone(spec.Labels), Managed: true, CreatedAt: at, Term: term.Name,
		},
	}
	if !spec.NoIPv4 {
		n.n.IPv4 = []netip.Addr{netip.AddrFrom4([4]byte{198, 18, byte(a.next >> 8), byte(a.next)})}
	}
	if !runningAt.After(at) {
		n.n.State = cloud.StateRunning
	}
	a.nodes[id] = n
	a.bill.Start(id, o, term, !spec.NoIPv4, at)
	return n
}

func (a *account) leadTime(o cloud.Offer, p cloud.Plan, idx int) time.Duration {
	lt := a.s.sc.Market.LeadTime[p.Kind]
	if o.LeadTime.P50 > 0 && o.LeadTime.P95 > 0 {
		lt = LeadTime{P50: o.LeadTime.P50, P95: o.LeadTime.P95}
	}
	if lt.P50 <= 0 {
		return 0
	}
	sigma := 0.0
	if lt.P95 > lt.P50 {
		sigma = math.Log(float64(lt.P95)/float64(lt.P50)) / 1.645
	}
	r := draw.Stream(a.s.seed, fmt.Sprintf("lead/%s/%s/%s/%d", a.snap.Name, o.Plan, o.Location, idx))
	return time.Duration(draw.LogNormal(r, float64(lt.P50), sigma))
}

func clone(n *node) *cloud.Node {
	c := n.n
	c.Labels = maps.Clone(n.n.Labels)
	c.IPv4 = slices.Clone(n.n.IPv4)
	if p, err := n.a.bill.PaidThrough(n.n.ID, n.a.s.now); err == nil {
		c.PaidThrough = p
	}
	return &c
}

func (a *account) Get(_ context.Context, id string) (*cloud.Node, error) {
	if err := a.down(); err != nil {
		return nil, err
	}
	n, ok := a.nodes[id]
	if !ok || n.gone() {
		return nil, fmt.Errorf("%s: node %s: %w", a.snap.Name, id, cloud.ErrNotFound)
	}
	return clone(n), nil
}

func (a *account) List(context.Context) ([]*cloud.Node, error) {
	if err := a.down(); err != nil {
		return nil, err
	}
	var out []*cloud.Node
	for _, n := range a.live() {
		out = append(out, clone(n))
	}
	return out, nil
}

func (a *account) SetLabels(_ context.Context, id string, labels map[string]string) (*cloud.Node, error) {
	if err := a.down(); err != nil {
		return nil, err
	}
	n, ok := a.nodes[id]
	if !ok || n.gone() {
		return nil, fmt.Errorf("%s: node %s: %w", a.snap.Name, id, cloud.ErrNotFound)
	}
	n.n.Labels = maps.Clone(labels)
	return clone(n), nil
}

func (a *account) Delete(_ context.Context, id string) error {
	if err := a.down(); err != nil {
		a.s.record(action{kind: "delete", relay: fleet.RelayID{Account: a.snap.Name, Node: id}, err: err, fault: "outage"})
		return err
	}
	n, ok := a.nodes[id]
	if !ok || n.gone() {
		return fmt.Errorf("%s: node %s: %w", a.snap.Name, id, cloud.ErrNotFound)
	}
	if n.n.State == cloud.StateDeleting {
		return nil
	}
	fault := a.s.fault("delete", a.s.sc.Actions.Delete)
	if fault == "fail" {
		a.s.record(action{kind: "delete", relay: n.id(), err: errTimeout, fault: fault})
		return fmt.Errorf("%s: %w", a.snap.Name, errTimeout)
	}
	a.bill.Stop(id, a.s.now)
	end := a.s.now
	if n.n.State == cloud.StateRunning && n.term.Notice > 0 {
		// A cancel: the node runs out its paid time.
		end, _ = a.bill.PaidThrough(id, a.s.now)
		n.endsAt = end
	} else {
		a.s.stopRelay(n)
	}
	n.n.State = cloud.StateDeleting
	n.deletedAt = a.s.now
	n.goneAt = end.Add(a.s.sc.Market.DeleteTime)
	if fault == "ambiguous" {
		a.s.record(action{kind: "delete", relay: n.id(), err: errTimeout, fault: fault})
		return fmt.Errorf("%s: %w", a.snap.Name, errTimeout)
	}
	a.s.record(action{kind: "delete", relay: n.id()})
	return nil
}

func (a *account) Catalog(context.Context) (*cloud.Catalog, error) {
	if err := a.down(); err != nil {
		return nil, err
	}
	// The snapshot's reading, which never changes.
	c := a.snap.Catalog
	return &c, nil
}

func (a *account) Availability(context.Context) (*cloud.Availability, error) {
	if err := a.down(); err != nil {
		return nil, err
	}
	av := &cloud.Availability{AsOf: a.s.now, Quotas: a.quotas(), Orderable: make([]cloud.PlanAt, 0, len(a.snap.Catalog.Offers))}
	for _, o := range a.snap.Catalog.Offers {
		pa := cloud.PlanAt{Plan: o.Plan, Location: o.Location}
		if !a.soldOut(pa) {
			av.Orderable = append(av.Orderable, pa)
		}
	}
	return av, nil
}

func (a *account) Usage(context.Context) (*cloud.Usage, error) {
	if err := a.down(); err != nil {
		return nil, err
	}
	m := time.Date(a.s.now.Year(), a.s.now.Month(), 1, 0, 0, 0, 0, time.UTC)
	c := a.bill.Charges(a.s.now)
	total := c.Total()
	return &cloud.Usage{AsOf: a.s.now, PeriodStart: m, PeriodEnd: m.AddDate(0, 1, 0), Accrued: &total}, nil
}

// advance moves the account's nodes through their states to now.
func (a *account) advance() {
	now := a.s.now
	for _, n := range a.live() {
		switch {
		case n.n.State == cloud.StateProvisioning && !n.stuck && !now.Before(n.runningAt):
			n.n.State = cloud.StateRunning
		case n.n.State == cloud.StateDeleting && !n.endsAt.IsZero() && !now.Before(n.endsAt):
			a.s.stopRelay(n)
			n.endsAt = time.Time{}
		case n.n.State == cloud.StateRunning && !n.failAt.IsZero() && !now.Before(n.failAt):
			a.s.stopRelay(n)
			n.n.State = cloud.StateFailed
			n.failedAt = now
			a.s.record(action{kind: "fail", relay: n.id()})
		}
	}
}

// accountNames is a sorted list of a snapshot's accounts a scenario keeps.
func accountNames(snap *cloud.Snapshot, keep []string) []string {
	var names []string
	for _, a := range snap.Accounts {
		if len(keep) == 0 || slices.Contains(keep, a.Name) {
			names = append(names, a.Name)
		}
	}
	slices.SortFunc(names, strings.Compare)
	return names
}
