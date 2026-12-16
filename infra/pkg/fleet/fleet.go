// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package fleet is what a fleet controller sees and acts on: relays bought
// through infra/pkg/cloud, their DNS routing and the swarms they carry.
package fleet

import (
	"context"
	"errors"
	"math/rand/v2"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// Controller decides the fleet's nodes, their routing and their swarms.
type Controller interface {
	Name() string
	// Interval is how often Step runs.
	Interval() time.Duration
	// Step returns the fleet the controller wants.
	Step(ctx context.Context, env Env) (*Desired, error)
}

// Persistent is a controller with state its reports can't rebuild, kept
// across its restarts.
type Persistent interface {
	Save() ([]byte, error)
	Load([]byte) error
}

// Env is what a controller reads of the fleet.
type Env interface {
	Now() time.Time
	// Accounts are the vendor accounts nodes are bought through.
	Accounts() *Accounts
	Telemetry() *Telemetry
	// Price is what a bad viewer-minute costs.
	Price() cloud.Money
	// Rand is the controller's own random stream.
	Rand() *rand.Rand
	// Oracle is nil unless the run gives the controller the truth.
	Oracle() Oracle
}

// Account is what a controller reads of a vendor account.
type Account interface {
	Name() string
	cloud.Market
}

// Accounts are the vendor accounts, sorted by name.
type Accounts struct {
	List []Account
	FX   cloud.FX
}

// Desired is the fleet a controller wants.
type Desired struct {
	// Keep are the relays kept: one the controller was shown and left out
	// is retired.
	Keep map[RelayID]bool
	// Cancel are kept relays to cancel at their terms' ends: a cancelled
	// relay is routed and carries swarms as the rest says until its node
	// ends.
	Cancel map[RelayID]bool
	// Routed are the kept relays the latency-routed name answers with once
	// they serve.
	Routed map[RelayID]bool
	// Swarms are each swarm's relays, its ingress aside; a swarm left out
	// is on none.
	Swarms map[SwarmID][]RelayID
	// Buys are nodes to create: a buy is done once a node has its name, and
	// dropped once left out.
	Buys []Buy
}

// NewDesired is an empty desired fleet.
func NewDesired() *Desired {
	return &Desired{Keep: map[RelayID]bool{}, Cancel: map[RelayID]bool{}, Routed: map[RelayID]bool{}, Swarms: map[SwarmID][]RelayID{}}
}

// Buy is a node to create through an account.
type Buy struct {
	Account string
	Spec    cloud.NodeSpec
}

// RelayID names a relay by its account and node ID.
type RelayID struct {
	Account string
	Node    string
}

// SwarmID names a swarm.
type SwarmID string

// ErrFull is an assignment past a relay's swarm limit.
var ErrFull = errors.New("fleet: relay carries its most swarms")

// SwarmControl starts and stops swarms on relays.
type SwarmControl interface {
	Assign(ctx context.Context, swarm SwarmID, relay RelayID) error
	Unassign(ctx context.Context, swarm SwarmID, relay RelayID) error
}

// DNS sets which relays the relays' name answers with.
type DNS interface {
	// SetRouted routes the relays routed maps to true and unroutes those it
	// maps to false, in one update. Failed are the relays it left as they
	// were, with why; err is an update that failed, after which any of the
	// rest may or may not have changed.
	SetRouted(ctx context.Context, routed map[RelayID]bool) (failed map[RelayID]error, err error)
}

// Lifecycle is a relay's life beside its node: its sign-in to the fleet's
// profile, its own name, and what it leaves behind.
type Lifecycle interface {
	// Unlock signs a locked relay in to the fleet's profile.
	Unlock(ctx context.Context, relay RelayID) error
	// SetNamed gives relays their own names' records, in one update.
	// Failed are the relays it left as they were, with why; err is an
	// update that failed, after which any of the rest may or may not have
	// changed.
	SetNamed(ctx context.Context, relays []RelayID) (failed map[RelayID]error, err error)
	// Forget deletes what l names.
	Forget(ctx context.Context, l Leftover) error
}

// Telemetry is what the relays last reported.
type Telemetry struct {
	AsOf   time.Time
	Relays []RelayReport
	Swarms []SwarmReport
	// Strays are relays the DNS name has records for that it should drop,
	// whatever the controller wants: those whose nodes the accounts don't
	// list, and those whose records are out of place.
	Strays []RelayID
	// Leftovers are what relays left that no relay the accounts list uses,
	// forgotten whatever the controller wants.
	Leftovers []Leftover
}

// Leftover is what relays named Name left that no live relay uses.
type Leftover struct {
	// Name is the relays' node name.
	Name string
	// Devices are their device records in the fleet's profile.
	Devices []uint64
	// Node is whether a cluster node is registered under the name.
	Node bool
	// Records is whether the name has records.
	Records bool
}

// RelayReport is a relay's report.
type RelayReport struct {
	ID RelayID
	// Name is the node's name.
	Name     string
	Location string
	Plan     string
	// Term is the name of the term the node bills on; empty is its offer's
	// first.
	Term  string
	State cloud.State
	// CreatedAt is when the node was ordered.
	CreatedAt time.Time
	// PaidThrough is when the node's current billing increment ends.
	PaidThrough time.Time
	// Serving is true while the controller reads and controls the relay
	// through its API.
	Serving bool
	// Routed is whether the DNS name has records for it.
	Routed bool
	// Locked is true while the relay's API answers but runs no session of
	// the profile for the controller to join.
	Locked bool
	// Named is whether the relay's own name has records at its addresses.
	Named bool
	// Unbooted is set on a delivered node waiting for its boot spec.
	Unbooted   bool
	EgressMbps float64
	// Swarms are the swarms assigned to it.
	Swarms []SwarmID
	// Ingress are the swarms it seeds from a streamer's push.
	Ingress []SwarmID
}

// SwarmReport is a live swarm as the relays see it.
type SwarmReport struct {
	ID SwarmID
	// BitrateMbps is the swarm's stream rate as its relays measure it, 0
	// while none does.
	BitrateMbps float64
	// Ingress is the relay seeding the swarm; nil for a streamer's own node,
	// or while a push has no relay.
	Ingress *RelayID
	Relays  []RelayID
	// Viewers are the swarm's viewers by where they are, and Unplaced
	// those of no known place.
	Viewers  []PlaceCount
	Unplaced int
	// Egress is each relay's upload to the swarm, the ingress relay's
	// included.
	Egress []RelayRate
}

// RelayRate is a rate at a relay.
type RelayRate struct {
	Relay RelayID
	Mbps  float64
}

// PlaceCount is a number of viewers at a place.
type PlaceCount struct {
	Place geo.Place
	N     int
}

// Oracle is the truth a scored run hides.
type Oracle interface {
	// Viewers are each live swarm's viewers by city at a time, past or
	// future.
	Viewers(at time.Time) map[SwarmID][]int
	// Home is a swarm's streamer's city.
	Home(swarm SwarmID) (geo.City, bool)
}
