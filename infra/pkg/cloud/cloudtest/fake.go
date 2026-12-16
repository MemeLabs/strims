// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package cloudtest is a fake provider and the conformance suites providers pass.
package cloudtest

import (
	"context"
	"fmt"
	"maps"
	"net/netip"
	"slices"
	"sync"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
)

// FakeVendor is the Fake's vendor.
const FakeVendor cloud.Vendor = "fake"

// Fake is an in-memory provider. A node runs from its second Get.
type Fake struct {
	ProviderName string
	Cat          cloud.Catalog
	// SoldOut offers refuse Create with ErrSoldOut.
	SoldOut map[cloud.PlanAt]bool
	// MaxInstances refuses Create past it with ErrQuota; 0 is unlimited.
	MaxInstances int

	mu    sync.Mutex
	nodes map[string]*cloud.Node
	gets  map[string]int
	next  int
}

var _ cloud.Provider = (*Fake)(nil)

// NewFake returns a Fake selling two plans at two locations.
func NewFake(name string) *Fake {
	hourly := func(rate float64) []cloud.Term {
		return []cloud.Term{{
			Name:       "hourly",
			Rate:       cloud.Money{Amount: rate, Currency: "EUR"},
			Increment:  time.Hour,
			Cap:        &cloud.Money{Amount: rate * 600, Currency: "EUR"},
			Commitment: time.Hour,
		}}
	}
	traffic := cloud.Traffic{
		Metered:      true,
		Pool:         cloud.PoolNode,
		Included:     20 << 40,
		Prorated:     true,
		OveragePerGB: cloud.Money{Amount: 0.001, Currency: "EUR"},
	}
	f := &Fake{
		ProviderName: name,
		Cat: cloud.Catalog{
			Locations: []cloud.Location{
				{ID: "fra", Country: "DE", City: "Frankfurt", Lat: 50.11, Lng: 8.68, Zone: "eu"},
				{ID: "ewr", Country: "US", City: "Newark", Lat: 40.74, Lng: -74.17, Zone: "us"},
			},
			Plans: []cloud.Plan{
				{ID: "small", Kind: cloud.KindCloud, CPUs: 2, Arch: "amd64", MemoryMiB: 4096, DiskGB: 40, NICMbps: 200},
				{ID: "large", Kind: cloud.KindCloud, CPUs: 8, DedicatedCPU: true, Arch: "amd64", MemoryMiB: 32768, DiskGB: 240, NICMbps: 10000},
			},
		},
		nodes: map[string]*cloud.Node{},
		gets:  map[string]int{},
	}
	for _, l := range f.Cat.Locations {
		f.Cat.Offers = append(f.Cat.Offers,
			cloud.Offer{Plan: "small", Location: l.ID, Terms: hourly(0.01), Traffic: traffic},
			cloud.Offer{Plan: "large", Location: l.ID, Terms: hourly(0.1), Traffic: traffic},
		)
	}
	return f
}

func (f *Fake) Name() string             { return f.ProviderName }
func (f *Fake) Vendor() cloud.Vendor     { return FakeVendor }
func (f *Fake) Features() cloud.Features { return cloud.Features{Labels: true, IPv6Only: true} }

// AddUnmanaged puts a node the package didn't create into the account.
func (f *Fake) AddUnmanaged(n cloud.Node) *cloud.Node {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.next++
	n.Provider = f.ProviderName
	n.ID = fmt.Sprint(f.next)
	n.Managed = false
	f.nodes[n.ID] = clone(&n)
	return clone(&n)
}

func (f *Fake) offer(plan, location string) (cloud.Offer, bool) {
	for _, o := range f.Cat.Offers {
		if o.Plan == plan && o.Location == location {
			return o, true
		}
	}
	return cloud.Offer{}, false
}

func (f *Fake) Create(_ context.Context, spec cloud.NodeSpec) (*cloud.Node, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	for _, n := range f.nodes {
		if n.Name == spec.Name {
			return clone(n), cloud.ErrExists
		}
	}
	o, ok := f.offer(spec.Plan, spec.Location)
	if !ok {
		return nil, fmt.Errorf("no offer of %s at %s: %w", spec.Plan, spec.Location, cloud.ErrNotFound)
	}
	term := o.Terms[0]
	if spec.Term != "" {
		i := slices.IndexFunc(o.Terms, func(t cloud.Term) bool { return t.Name == spec.Term })
		if i < 0 {
			return nil, fmt.Errorf("term %q: %w", spec.Term, cloud.ErrUnsupported)
		}
		term = o.Terms[i]
	}
	if f.SoldOut[cloud.PlanAt{Plan: spec.Plan, Location: spec.Location}] {
		return nil, cloud.ErrSoldOut
	}
	if f.MaxInstances > 0 && len(f.nodes) >= f.MaxInstances {
		return nil, cloud.ErrQuota
	}
	f.next++
	now := time.Now().UTC().Truncate(time.Second)
	n := &cloud.Node{
		Provider:    f.ProviderName,
		ID:          fmt.Sprint(f.next),
		Name:        spec.Name,
		Location:    spec.Location,
		Plan:        spec.Plan,
		State:       cloud.StateProvisioning,
		IPv6:        []netip.Addr{netip.AddrFrom16([16]byte{0x20, 0x01, 0x0d, 0xb8, 15: byte(f.next)})},
		Labels:      maps.Clone(spec.Labels),
		Managed:     true,
		CreatedAt:   now,
		Term:        term.Name,
		PaidThrough: now.Add(term.Increment),
	}
	if !spec.NoIPv4 {
		n.IPv4 = []netip.Addr{netip.AddrFrom4([4]byte{192, 0, 2, byte(f.next)})}
	}
	f.nodes[n.ID] = n
	return clone(n), nil
}

func (f *Fake) Get(_ context.Context, id string) (*cloud.Node, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	n, ok := f.nodes[id]
	if !ok {
		return nil, cloud.ErrNotFound
	}
	f.gets[id]++
	if n.State == cloud.StateProvisioning && f.gets[id] > 1 {
		n.State = cloud.StateRunning
	}
	return clone(n), nil
}

func (f *Fake) List(context.Context) ([]*cloud.Node, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	ns := make([]*cloud.Node, 0, len(f.nodes))
	for _, n := range f.nodes {
		ns = append(ns, clone(n))
	}
	slices.SortFunc(ns, func(a, b *cloud.Node) int { return a.CreatedAt.Compare(b.CreatedAt) })
	return ns, nil
}

func (f *Fake) managed(id string) (*cloud.Node, error) {
	n, ok := f.nodes[id]
	if !ok {
		return nil, cloud.ErrNotFound
	}
	if !n.Managed {
		return nil, cloud.ErrUnmanaged
	}
	return n, nil
}

func (f *Fake) SetLabels(_ context.Context, id string, labels map[string]string) (*cloud.Node, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	n, err := f.managed(id)
	if err != nil {
		return nil, err
	}
	n.Labels = maps.Clone(labels)
	return clone(n), nil
}

func (f *Fake) Delete(_ context.Context, id string) error {
	f.mu.Lock()
	defer f.mu.Unlock()
	if _, err := f.managed(id); err != nil {
		return err
	}
	delete(f.nodes, id)
	return nil
}

func (f *Fake) Catalog(context.Context) (*cloud.Catalog, error) {
	c := f.Cat
	c.AsOf = time.Now()
	c.Locations = slices.Clone(c.Locations)
	c.Plans = slices.Clone(c.Plans)
	c.Offers = slices.Clone(c.Offers)
	return &c, nil
}

func (f *Fake) Availability(ctx context.Context) (*cloud.Availability, error) {
	a := &cloud.Availability{AsOf: time.Now()}
	for _, o := range f.Cat.Offers {
		at := cloud.PlanAt{Plan: o.Plan, Location: o.Location}
		if !f.SoldOut[at] {
			a.Orderable = append(a.Orderable, at)
		}
	}
	if f.MaxInstances > 0 {
		ns, _ := f.List(ctx)
		a.Quotas = cloud.ConfigQuotas(map[cloud.Resource]int64{cloud.ResourceInstances: int64(f.MaxInstances)}, ns, f.Cat.Plans)
	}
	return a, nil
}

func (f *Fake) Usage(ctx context.Context) (*cloud.Usage, error) {
	now := time.Now().UTC()
	start := time.Date(now.Year(), now.Month(), 1, 0, 0, 0, 0, time.UTC)
	u := &cloud.Usage{AsOf: now, PeriodStart: start, PeriodEnd: start.AddDate(0, 1, 0)}
	ns, _ := f.List(ctx)
	for _, n := range ns {
		o, _ := f.offer(n.Plan, n.Location)
		u.Pools = append(u.Pools, cloud.TrafficPool{
			Scope:        cloud.PoolNode,
			Node:         n.ID,
			Included:     o.Traffic.Included,
			OveragePerGB: o.Traffic.OveragePerGB,
		})
		u.Nodes = append(u.Nodes, cloud.NodeUsage{Node: n.ID})
	}
	return u, nil
}

func clone(n *cloud.Node) *cloud.Node {
	c := *n
	c.IPv4 = slices.Clone(n.IPv4)
	c.IPv6 = slices.Clone(n.IPv6)
	c.Labels = maps.Clone(n.Labels)
	return &c
}
