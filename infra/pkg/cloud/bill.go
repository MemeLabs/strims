// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"fmt"
	"time"
)

// Charges are a bill's amounts by kind, in one currency.
type Charges struct {
	Currency string
	Compute  float64
	Setup    float64
	IPv4     float64
	Traffic  float64
}

// Total is the sum of every kind.
func (c Charges) Total() Money {
	return Money{Amount: c.Compute + c.Setup + c.IPv4 + c.Traffic, Currency: c.Currency}
}

func (c Charges) sub(o Charges) Charges {
	return Charges{
		Currency: c.Currency,
		Compute:  c.Compute - o.Compute,
		Setup:    c.Setup - o.Setup,
		IPv4:     c.IPv4 - o.IPv4,
		Traffic:  c.Traffic - o.Traffic,
	}
}

// Bill accrues an account's charges as its vendor bills them, by calendar
// month in UTC.
type Bill struct {
	currency string
	nodes    []*billed
	byID     map[string]*billed
}

type billed struct {
	id       string
	location string
	offer    Offer
	term     Term
	ipv4     bool
	created  time.Time
	// stopped is zero while the node runs.
	stopped time.Time
	// egress is bytes by billing month.
	egress map[time.Time]uint64
}

// NewBill returns an empty bill.
func NewBill() *Bill {
	return &Bill{byID: map[string]*billed{}}
}

// Start bills node id on o and t from at; ipv4 is whether it holds a public
// IPv4 address.
func (b *Bill) Start(id string, o Offer, t Term, ipv4 bool, at time.Time) error {
	if _, ok := b.byID[id]; ok {
		return fmt.Errorf("cloud: bill: node %s started twice", id)
	}
	if t.Increment <= 0 {
		return fmt.Errorf("cloud: term %q has no increment", t.Name)
	}
	cur := t.Rate.Currency
	if b.currency != "" && cur != b.currency {
		return fmt.Errorf("cloud: mixed currencies %s and %s", b.currency, cur)
	}
	for _, m := range []*Money{t.Cap, &t.Setup, o.IPv4} {
		if m != nil && m.Amount != 0 {
			if err := sameCurrency(t.Rate, *m); err != nil {
				return err
			}
		}
	}
	if o.Traffic.Metered && o.Traffic.OveragePerGB.Amount != 0 {
		if err := sameCurrency(t.Rate, o.Traffic.OveragePerGB); err != nil {
			return err
		}
	}
	b.currency = cur
	n := &billed{id: id, location: o.Location, offer: o, term: t, ipv4: ipv4 && o.IPv4 != nil, created: at, egress: map[time.Time]uint64{}}
	b.nodes = append(b.nodes, n)
	b.byID[id] = n
	return nil
}

// Egress adds bytes node id sent at at.
func (b *Bill) Egress(id string, bytes uint64, at time.Time) error {
	n, ok := b.byID[id]
	if !ok {
		return fmt.Errorf("cloud: bill: no node %s", id)
	}
	n.egress[monthOf(at)] += bytes
	return nil
}

// Stop ends node id's billing at at, past its commitment and notice.
func (b *Bill) Stop(id string, at time.Time) error {
	n, ok := b.byID[id]
	if !ok {
		return fmt.Errorf("cloud: bill: no node %s", id)
	}
	if !n.stopped.IsZero() {
		return fmt.Errorf("cloud: bill: node %s stopped twice", id)
	}
	if at.Before(n.created) {
		at = n.created
	}
	n.stopped = at
	return nil
}

// Charges is what the nodes owe at at: a running node's started increments,
// and a stopped node's through its commitment and notice.
func (b *Bill) Charges(at time.Time) Charges {
	c := Charges{Currency: b.currency}
	for _, n := range b.nodes {
		if n.created.After(at) {
			continue
		}
		nc := n.charges(at)
		c.Compute += nc.Compute
		c.Setup += nc.Setup
		c.IPv4 += nc.IPv4
	}
	c.Traffic = b.traffic(at)
	return c
}

// Accrued is what the nodes' service through at costs: Charges at at, less
// the share past at of each node's increment running at at, and without
// the increments a commitment or notice starts after at.
func (b *Bill) Accrued(at time.Time) Charges {
	c := Charges{Currency: b.currency}
	for _, n := range b.nodes {
		if n.created.After(at) {
			continue
		}
		nc := n.accrued(at)
		c.Compute += nc.Compute
		c.Setup += nc.Setup
		c.IPv4 += nc.IPv4
	}
	c.Traffic = b.traffic(at)
	return c
}

// NodeAccrued is node id's service through at, traffic aside.
func (b *Bill) NodeAccrued(id string, at time.Time) (Charges, error) {
	n, ok := b.byID[id]
	if !ok {
		return Charges{}, fmt.Errorf("cloud: bill: no node %s", id)
	}
	c := n.accrued(at)
	c.Currency = b.currency
	return c, nil
}

// KeepCost is what running node id from from until to costs beyond stopping
// it at from, traffic aside.
func (b *Bill) KeepCost(id string, from, to time.Time) (Charges, error) {
	n, ok := b.byID[id]
	if !ok {
		return Charges{}, fmt.Errorf("cloud: bill: no node %s", id)
	}
	if !n.stopped.IsZero() && !n.stopped.After(from) {
		return Charges{Currency: b.currency}, nil
	}
	if to.Before(from) {
		to = from
	}
	early, late := *n, *n
	early.stopped, late.stopped = from, to
	far := to.Add(n.term.Commitment + n.term.Notice + n.term.Increment)
	c := late.charges(far).sub(early.charges(far))
	c.Currency = b.currency
	return c, nil
}

// PaidThrough is when the increments node id owes at at end: for a running
// node the end of its started increment, or of the month once the month's
// increments reach the cap.
func (b *Bill) PaidThrough(id string, at time.Time) (time.Time, error) {
	n, ok := b.byID[id]
	if !ok {
		return time.Time{}, fmt.Errorf("cloud: bill: no node %s", id)
	}
	end := n.owedUntil(at)
	inc := n.term.Increment
	k := (end.Sub(n.created) + inc - 1) / inc
	if k == 0 {
		k = 1
	}
	paid := n.created.Add(k * inc)
	if n.term.Cap != nil {
		m := monthOf(paid.Add(-time.Nanosecond))
		started := n.increments(m, nextMonth(m), paid)
		if termCharge(n.term, started) >= n.term.Cap.Amount {
			paid = nextMonth(m)
		}
	}
	return paid, nil
}

// owedUntil is the end of the span whose started increments the node owes
// at at.
func (n *billed) owedUntil(at time.Time) time.Time {
	if n.stopped.IsZero() || n.stopped.After(at) {
		return at
	}
	end := n.stopped.Add(n.term.Notice)
	if c := n.created.Add(n.term.Commitment); c.After(end) {
		end = c
	}
	return end
}

// lived is the end of the node's life as at at.
func (n *billed) lived(at time.Time) time.Time {
	if n.stopped.IsZero() || n.stopped.After(at) {
		return at
	}
	return n.stopped
}

// increments counts the node's increments starting in [lo, hi) and before
// end.
func (n *billed) increments(lo, hi, end time.Time) int {
	if lo.Before(n.created) {
		lo = n.created
	}
	if end.Before(hi) {
		hi = end
	}
	if !hi.After(lo) {
		return 0
	}
	inc := n.term.Increment
	first := (lo.Sub(n.created) + inc - 1) / inc
	last := (hi.Sub(n.created) + inc - 1) / inc
	return int(last - first)
}

func (n *billed) charges(at time.Time) Charges {
	return n.chargesTo(n.owedUntil(at), n.lived(at))
}

func (n *billed) accrued(at time.Time) Charges {
	owed := n.owedUntil(at)
	if owed.Before(at) {
		return n.chargesTo(owed, n.lived(at))
	}
	c := n.chargesTo(at, n.lived(at))
	inc := n.term.Increment
	if start := n.created.Add(at.Sub(n.created) / inc * inc); start.Before(at) {
		m := monthOf(start)
		k := n.increments(m, nextMonth(m), at)
		c.Compute -= (termCharge(n.term, k) - termCharge(n.term, k-1)) * float64(start.Add(inc).Sub(at)) / float64(inc)
	}
	return c
}

// chargesTo is the increments started before owed and the IPv4 held until
// life.
func (n *billed) chargesTo(owed, life time.Time) Charges {
	c := Charges{Setup: n.term.Setup.Amount}
	for m := monthOf(n.created); m.Before(owed); m = nextMonth(m) {
		c.Compute += termCharge(n.term, n.increments(m, nextMonth(m), owed))
	}
	if n.ipv4 {
		for m := monthOf(n.created); m.Before(life); m = nextMonth(m) {
			c.IPv4 += ipv4Charge(*n.offer.IPv4, overlap(n.created, life, m, nextMonth(m)))
		}
	}
	return c
}

// traffic is the overage of every pool in every month through at.
func (b *Bill) traffic(at time.Time) float64 {
	var first time.Time
	for _, n := range b.nodes {
		if first.IsZero() || n.created.Before(first) {
			first = n.created
		}
	}
	var total float64
	for m := monthOf(first); !first.IsZero() && !m.After(at); m = nextMonth(m) {
		for _, p := range b.pools(m, at) {
			total += overage(p.traffic, p.used, p.allowance+p.free)
		}
	}
	return total
}

// pool is a traffic pool's billing month.
type pool struct {
	TrafficPool
	traffic Traffic
	// allowance is what its nodes added; free is the pool's own.
	allowance, free, used float64
	// billed is whether a node of it existed in the month.
	billed bool
}

// pools are the metered pools of month m as at at, in the order their
// first nodes started.
func (b *Bill) pools(m, at time.Time) []*pool {
	by := map[string]*pool{}
	var ps []*pool
	for _, n := range b.nodes {
		tr := n.offer.Traffic
		if !tr.Metered || n.created.After(at) {
			continue
		}
		key, tp := "account", TrafficPool{Scope: PoolAccount}
		switch tr.Pool {
		case PoolNode:
			key, tp = "node/"+n.id, TrafficPool{Scope: PoolNode, Node: n.id}
		case PoolLocation:
			key, tp = "location/"+n.location, TrafficPool{Scope: PoolLocation, Location: n.location}
		}
		p, ok := by[key]
		if !ok {
			tp.OveragePerGB = tr.OveragePerGB
			p = &pool{TrafficPool: tp, traffic: tr}
			by[key] = p
			ps = append(ps, p)
		}
		p.used += float64(n.egress[m])
		if d := overlap(n.created, n.lived(at), m, nextMonth(m)); d > 0 {
			p.allowance += allowance(tr, d)
			p.free = max(p.free, float64(tr.PoolIncluded))
			p.billed = true
		}
	}
	return ps
}

// Usage is at's billing month through at: its metered pools, their
// allowances accrued so far, and the egress of the nodes billed in it.
func (b *Bill) Usage(at time.Time) ([]TrafficPool, []NodeUsage) {
	m := monthOf(at)
	var pools []TrafficPool
	for _, p := range b.pools(m, at) {
		if !p.billed {
			continue
		}
		tp := p.TrafficPool
		tp.Included, tp.Used = uint64(p.allowance+p.free), uint64(p.used)
		pools = append(pools, tp)
	}
	var nodes []NodeUsage
	for _, n := range b.nodes {
		if !n.created.After(at) && overlap(n.created, n.lived(at), m, nextMonth(m)) > 0 {
			nodes = append(nodes, NodeUsage{Node: n.id, EgressBytes: n.egress[m]})
		}
	}
	return pools, nodes
}

// termCharge is what n increments started in one billing month cost.
func termCharge(t Term, n int) float64 {
	c := t.Rate.Amount * float64(n)
	if t.Cap != nil {
		c = min(c, t.Cap.Amount)
	}
	return c
}

// ipv4Charge is a monthly IPv4 price over d of one billing month.
func ipv4Charge(monthly Money, d time.Duration) float64 {
	return min(monthly.Amount*float64(d)/float64(Month), monthly.Amount)
}

// allowance is what a node existing d of a billing month adds to its pool.
func allowance(tr Traffic, d time.Duration) float64 {
	if !tr.Prorated {
		return float64(tr.Included)
	}
	return float64(tr.Included) * min(float64(d)/float64(Month), 1)
}

// overage is what used egress bytes beyond allowance cost.
func overage(tr Traffic, used, allowance float64) float64 {
	if !tr.Metered || used <= allowance {
		return 0
	}
	return (used - allowance) / 1e9 * tr.OveragePerGB.Amount
}

func monthOf(t time.Time) time.Time {
	u := t.UTC()
	return time.Date(u.Year(), u.Month(), 1, 0, 0, 0, 0, time.UTC)
}

func nextMonth(m time.Time) time.Time { return m.AddDate(0, 1, 0) }

// overlap is the length of [a0, a1) within [b0, b1).
func overlap(a0, a1, b0, b1 time.Time) time.Duration {
	lo, hi := a0, a1
	if b0.After(lo) {
		lo = b0
	}
	if b1.Before(hi) {
		hi = b1
	}
	if !hi.After(lo) {
		return 0
	}
	return hi.Sub(lo)
}
