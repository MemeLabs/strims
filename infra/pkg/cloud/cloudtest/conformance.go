// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloudtest

import (
	"context"
	"errors"
	"maps"
	"slices"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
)

// Lifecycle creates a node from spec, exercises p's Nodes on it and deletes
// it, polling at poll's pace.
func Lifecycle(t *testing.T, p cloud.Provider, spec cloud.NodeSpec, poll cloud.Poller) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Minute)
	defer cancel()

	n, err := p.Create(ctx, spec)
	if err != nil {
		t.Fatalf("Create: %v", err)
	}
	deleted := false
	t.Cleanup(func() {
		if !deleted {
			if err := p.Delete(context.Background(), n.ID); err != nil {
				t.Errorf("cleanup: Delete %s: %v", n.ID, err)
			}
		}
	})
	if n.ID == "" || n.Provider != p.Name() || n.Name != spec.Name || n.Location != spec.Location || n.Plan != spec.Plan || !n.Managed {
		t.Fatalf("Create = %+v, want a managed node of %s from %+v", n, p.Name(), spec)
	}

	dup, err := p.Create(ctx, spec)
	if !errors.Is(err, cloud.ErrExists) || dup == nil || dup.ID != n.ID {
		t.Errorf("second Create = %+v, %v; want node %s, ErrExists", dup, err, n.ID)
	}

	run, _, err := poll.WaitRunning(ctx, p, n.ID)
	if err != nil {
		t.Fatalf("WaitRunning: %v", err)
	}
	if !spec.NoIPv4 && len(run.IPv4) == 0 {
		t.Errorf("running node has no IPv4: %+v", run)
	}
	if run.CreatedAt.IsZero() || !run.PaidThrough.After(run.CreatedAt) || run.Term == "" {
		t.Errorf("running node's billing = %s %s..%s, want a term paid past creation", run.Term, run.CreatedAt, run.PaidThrough)
	}
	if p.Features().Labels && !maps.Equal(run.Labels, spec.Labels) {
		t.Errorf("labels = %v, want %v", run.Labels, spec.Labels)
	}

	ns, err := p.List(ctx)
	if err != nil {
		t.Fatalf("List: %v", err)
	}
	if i := slices.IndexFunc(ns, func(m *cloud.Node) bool { return m.ID == n.ID }); i < 0 || !ns[i].Managed {
		t.Errorf("List lacks managed node %s", n.ID)
	}

	labels := map[string]string{"strims.gg/cloudtest": "lifecycle"}
	ln, err := p.SetLabels(ctx, n.ID, labels)
	switch {
	case !p.Features().Labels:
		if !errors.Is(err, cloud.ErrUnsupported) {
			t.Errorf("SetLabels without Features.Labels = %v, want ErrUnsupported", err)
		}
	case err != nil:
		t.Errorf("SetLabels: %v", err)
	case !maps.Equal(ln.Labels, labels):
		t.Errorf("SetLabels = %v, want %v", ln.Labels, labels)
	default:
		if g, err := p.Get(ctx, n.ID); err != nil || !maps.Equal(g.Labels, labels) {
			t.Errorf("Get after SetLabels = %+v, %v; want labels %v", g, err, labels)
		}
	}

	if err := p.Delete(ctx, n.ID); err != nil {
		t.Fatalf("Delete: %v", err)
	}
	deleted = true
	for delay := poll.Delay; ; delay = min(delay*3/2, poll.Max) {
		g, err := p.Get(ctx, n.ID)
		if errors.Is(err, cloud.ErrNotFound) || err == nil && g.State == cloud.StateDeleting {
			break
		}
		if err != nil {
			t.Fatalf("Get after Delete: %v", err)
		}
		if err := poll.Sleep(ctx, delay); err != nil {
			t.Fatalf("node %s still %s after Delete", n.ID, g.State)
		}
	}
}

// Market checks the consistency of p's market data.
func Market(t *testing.T, p cloud.Provider) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Minute)
	defer cancel()

	locations := catalog(ctx, t, p)
	ns, err := p.List(ctx)
	if err != nil {
		t.Fatalf("List: %v", err)
	}
	nodes := map[string]bool{}
	for _, n := range ns {
		nodes[n.ID] = true
		if n.Provider != p.Name() || n.ID == "" || n.State == "" {
			t.Errorf("node %+v", n)
		}
	}
	u, err := p.Usage(ctx)
	if err != nil {
		t.Fatalf("Usage: %v", err)
	}
	if u.AsOf.IsZero() || !u.PeriodStart.Before(u.PeriodEnd) {
		t.Errorf("Usage period %s..%s as of %s", u.PeriodStart, u.PeriodEnd, u.AsOf)
	}
	for _, pool := range u.Pools {
		switch pool.Scope {
		case cloud.PoolNode:
			if !nodes[pool.Node] {
				t.Errorf("pool of unlisted node %q", pool.Node)
			}
		case cloud.PoolLocation:
			if !locations[pool.Location] {
				t.Errorf("pool of unknown location %q", pool.Location)
			}
		case cloud.PoolAccount:
		default:
			t.Errorf("pool scope %q", pool.Scope)
		}
		if len(pool.OveragePerGB.Currency) != 3 {
			t.Errorf("pool %+v has no overage currency", pool)
		}
	}
	for _, nu := range u.Nodes {
		if !nodes[nu.Node] {
			t.Errorf("usage of unlisted node %q", nu.Node)
		}
	}
}

// Catalog checks the consistency of p's catalog and availability.
func Catalog(t *testing.T, p cloud.Provider) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Minute)
	defer cancel()
	catalog(ctx, t, p)
}

// catalog checks p's catalog and availability and returns its locations.
func catalog(ctx context.Context, t *testing.T, p cloud.Provider) map[string]bool {
	c, err := p.Catalog(ctx)
	if err != nil {
		t.Fatalf("Catalog: %v", err)
	}
	if c.AsOf.IsZero() {
		t.Error("Catalog.AsOf is zero")
	}
	locations := map[string]bool{}
	for _, l := range c.Locations {
		if l.ID == "" || locations[l.ID] || len(l.Country) != 2 || l.City == "" {
			t.Errorf("location %+v: want a unique ID, a country code and a city", l)
		}
		if l.Lat < -90 || l.Lat > 90 || l.Lng < -180 || l.Lng > 180 || l.Lat == 0 && l.Lng == 0 {
			t.Errorf("location %s at %f,%f", l.ID, l.Lat, l.Lng)
		}
		locations[l.ID] = true
	}
	plans := map[string]bool{}
	for _, pl := range c.Plans {
		if pl.ID == "" || plans[pl.ID] || pl.CPUs <= 0 || pl.MemoryMiB <= 0 || pl.Kind == "" || pl.Arch != "amd64" && pl.Arch != "arm64" {
			t.Errorf("plan %+v: want a unique ID, a kind, an arch, CPUs and memory", pl)
		}
		plans[pl.ID] = true
	}
	if len(c.Offers) == 0 {
		t.Error("Catalog has no offers")
	}
	offers := map[cloud.PlanAt]bool{}
	for _, o := range c.Offers {
		at := cloud.PlanAt{Plan: o.Plan, Location: o.Location}
		if !plans[o.Plan] || !locations[o.Location] || offers[at] {
			t.Errorf("offer of %s at %s: want a unique offer of a catalog plan at a catalog location", o.Plan, o.Location)
		}
		offers[at] = true
		if len(o.Terms) == 0 {
			t.Errorf("offer of %s at %s has no terms", o.Plan, o.Location)
		}
		for _, tm := range o.Terms {
			if tm.Name == "" || tm.Rate.Amount < 0 || len(tm.Rate.Currency) != 3 || tm.Increment <= 0 {
				t.Errorf("offer of %s at %s: term %+v", o.Plan, o.Location, tm)
			}
			if _, err := cloud.MonthlyCost(o, tm, cloud.Load{EgressMbps: 100}); err != nil {
				t.Errorf("offer of %s at %s: MonthlyCost: %v", o.Plan, o.Location, err)
			}
		}
		if o.Traffic.Metered && (o.Traffic.Pool == "" || len(o.Traffic.OveragePerGB.Currency) != 3) {
			t.Errorf("offer of %s at %s: metered traffic %+v", o.Plan, o.Location, o.Traffic)
		}
	}

	a, err := p.Availability(ctx)
	if err != nil {
		t.Fatalf("Availability: %v", err)
	}
	if a.AsOf.IsZero() {
		t.Error("Availability.AsOf is zero")
	}
	for _, at := range a.Orderable {
		if !offers[at] {
			t.Errorf("orderable %+v isn't an offer", at)
		}
	}
	for _, q := range a.Quotas {
		if q.Location != "" && !locations[q.Location] || q.Resource == "" || q.Limit < 0 || q.Used < 0 {
			t.Errorf("quota %+v", q)
		}
		for _, id := range q.Plans {
			if !plans[id] {
				t.Errorf("quota %+v counts plan %s, not in the catalog", q, id)
			}
		}
	}
	return locations
}
