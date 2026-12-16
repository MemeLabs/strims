// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloud

import (
	"slices"
	"time"
)

// Month is the billing month prices are compared over.
const Month = 730 * time.Hour

// Money is an amount in an ISO 4217 currency.
type Money struct {
	Amount   float64
	Currency string
}

// Catalog is what an account sells.
type Catalog struct {
	AsOf      time.Time
	Locations []Location
	Plans     []Plan
	Offers    []Offer
}

// Location is a vendor site nodes are placed in.
type Location struct {
	ID string
	// Country is ISO 3166-1 alpha-2.
	Country string
	City    string
	Lat     float64
	Lng     float64
	// Zone is the vendor's private-network scope; traffic between nodes of
	// one zone over the vendor's private network is free.
	Zone string
}

// PlanKind is virtual or bare metal.
type PlanKind string

const (
	KindCloud PlanKind = "cloud"
	KindMetal PlanKind = "metal"
)

// Plan is a machine size.
type Plan struct {
	ID           string
	Kind         PlanKind
	CPUs         int
	DedicatedCPU bool
	// Arch is a GOARCH: amd64 or arm64.
	Arch      string
	MemoryMiB int
	DiskGB    int
	// NICMbps is the vendor's advertised egress bandwidth; 0 if unpublished.
	NICMbps int
	// EgressMbps is the plan's likely sustained egress from public
	// benchmarks; 0 if unestimated.
	EgressMbps float64
}

// Offer is a plan sold at a location.
type Offer struct {
	Plan     string
	Location string
	// Terms are the ways the offer is billed; the first is the default.
	Terms   []Term
	Traffic Traffic
	// IPv4 is the monthly price of a public IPv4 address; nil if included.
	IPv4     *Money
	LeadTime LeadTime
	// UnavailableAfter is when the vendor stops selling the offer; zero if
	// unannounced.
	UnavailableAfter time.Time
}

// Term is a way of paying for a node.
type Term struct {
	Name string
	// Rate is charged per started Increment.
	Rate      Money
	Increment time.Duration
	// Cap bounds the charge per Month; nil if uncapped.
	Cap *Money
	// Commitment is the shortest billed lifetime.
	Commitment time.Duration
	Setup      Money
	// Notice is how long before an increment ends a cancellation must come.
	Notice time.Duration
}

// PoolScope is what a traffic allowance is shared by.
type PoolScope string

const (
	PoolNode     PoolScope = "node"
	PoolLocation PoolScope = "location"
	PoolAccount  PoolScope = "account"
)

// Traffic is an offer's egress billing.
type Traffic struct {
	// Metered is false when egress is free at any volume.
	Metered bool
	Pool    PoolScope
	// Included is the egress bytes per Month a node adds to its pool.
	Included uint64
	// Prorated is true when Included shrinks with the hours a node exists.
	Prorated bool
	// PoolIncluded is the egress bytes per Month the pool includes however
	// many nodes it has: an account's free tier.
	PoolIncluded uint64
	// OveragePerGB is charged per 10^9 egress bytes beyond the pool's allowance.
	OveragePerGB Money
}

// LeadTime is how long an order takes to run; 0 is unknown.
type LeadTime struct {
	// Vendor is the vendor's delivery estimate.
	Vendor time.Duration
	// P50 and P95 are measured create-to-running times.
	P50 time.Duration
	P95 time.Duration
}

// Availability is what can be ordered now and the account's limits.
type Availability struct {
	AsOf      time.Time
	Orderable []PlanAt
	Quotas    []Quota
}

// PlanAt is a plan at a location.
type PlanAt struct {
	Plan     string
	Location string
}

// Resource is a quota's unit.
type Resource string

const (
	ResourceInstances Resource = "instances"
	ResourceCPUs      Resource = "cpus"
	// ResourceSharedCPUs and ResourceDedicatedCPUs are the CPUs of plans
	// without and with dedicated CPUs.
	ResourceSharedCPUs    Resource = "shared_cpus"
	ResourceDedicatedCPUs Resource = "dedicated_cpus"
	ResourceMemoryMiB     Resource = "memory_mib"
	ResourceIPv4          Resource = "ipv4"
)

// Quota is a limit on an account's nodes.
type Quota struct {
	// Location is empty for an account-wide quota.
	Location string
	Resource Resource
	// Plans are the plan IDs the quota counts; empty is every plan.
	Plans []string
	Limit int64
	Used  int64
	// FromConfig is set when Limit comes from the config, not the vendor.
	FromConfig bool
}

// Uses is what a node of p takes of r.
func (p Plan) Uses(r Resource) int64 {
	switch r {
	case ResourceInstances, ResourceIPv4:
		return 1
	case ResourceCPUs:
		return int64(p.CPUs)
	case ResourceSharedCPUs:
		if !p.DedicatedCPU {
			return int64(p.CPUs)
		}
	case ResourceDedicatedCPUs:
		if p.DedicatedCPU {
			return int64(p.CPUs)
		}
	case ResourceMemoryMiB:
		return int64(p.MemoryMiB)
	}
	return 0
}

// Of is what a node of p takes of q.
func (q Quota) Of(p Plan) int64 {
	if len(q.Plans) > 0 && !slices.Contains(q.Plans, p.ID) {
		return 0
	}
	return p.Uses(q.Resource)
}

// Fits reports whether one more node of p at location stays within qs.
func Fits(qs []Quota, p Plan, location string) bool {
	for _, q := range qs {
		if (q.Location == "" || q.Location == location) && q.Used+q.Of(p) > q.Limit {
			return false
		}
	}
	return true
}

// Usage is an account's billing period so far.
type Usage struct {
	AsOf        time.Time
	PeriodStart time.Time
	PeriodEnd   time.Time
	Pools       []TrafficPool
	Nodes       []NodeUsage
	// Accrued is the period's charges so far; nil if unknown.
	Accrued *Money
	// Balance is prepaid credit left; nil if the account isn't prepaid.
	Balance *Money
}

// TrafficPool is an egress allowance and its use this period.
type TrafficPool struct {
	Scope PoolScope
	// Location is set for PoolLocation and Node for PoolNode.
	Location string
	Node     string
	// Included is the allowance accrued so far this period, the pool's own
	// included.
	Included     uint64
	Used         uint64
	OveragePerGB Money
}

// NodeUsage is a node's traffic this period.
type NodeUsage struct {
	Node         string
	EgressBytes  uint64
	IngressBytes uint64
}
