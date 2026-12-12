// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package fleet is what a fleet controller sees and acts on: relays bought
// through infra/pkg/cloud, their DNS routing and the swarms they carry.
package fleet

import (
	"context"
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
	Step(ctx context.Context, env Env) error
}

// Env is a controller's view of the fleet and its levers.
type Env interface {
	Now() time.Time
	// Accounts are the vendor accounts nodes are bought through.
	Accounts() *cloud.Providers
	Telemetry() *Telemetry
	Swarms() SwarmControl
	DNS() DNS
	// Price is what a bad viewer-minute costs.
	Price() cloud.Money
	// Rand is the controller's own random stream.
	Rand() *rand.Rand
	// Oracle is nil unless the run gives the controller the truth.
	Oracle() Oracle
}

// RelayID names a relay by its account and node ID.
type RelayID struct {
	Account string
	Node    string
}

// SwarmID names a swarm.
type SwarmID string

// SwarmControl starts and stops swarms on relays.
type SwarmControl interface {
	Assign(ctx context.Context, swarm SwarmID, relay RelayID) error
	Unassign(ctx context.Context, swarm SwarmID, relay RelayID) error
}

// DNS sets which relays the latency-routed name answers with.
type DNS interface {
	SetRouted(ctx context.Context, relay RelayID, routed bool) error
}

// Telemetry is what the relays last reported.
type Telemetry struct {
	AsOf   time.Time
	Relays []RelayReport
	Swarms []SwarmReport
}

// RelayReport is a relay's report.
type RelayReport struct {
	ID       RelayID
	Location string
	Plan     string
	State    cloud.State
	// Serving is true once the relay's node runs and its service is up.
	Serving    bool
	Routed     bool
	EgressMbps float64
	// Swarms are the swarms assigned to it.
	Swarms []SwarmID
	// Ingress are the swarms it seeds from a streamer's push.
	Ingress []SwarmID
}

// SwarmReport is a live swarm as the relays see it.
type SwarmReport struct {
	ID          SwarmID
	BitrateMbps float64
	// Ingress is the relay seeding the swarm; nil for a streamer's own node,
	// or while a push has no relay.
	Ingress *RelayID
	Relays  []RelayID
	// Viewers are the swarm's viewers by the relay they bootstrapped
	// through.
	Viewers []RelayCount
	// Egress is each relay's upload to the swarm, the ingress relay's
	// included.
	Egress []RelayRate
}

// RelayRate is a rate at a relay.
type RelayRate struct {
	Relay RelayID
	Mbps  float64
}

// RelayCount is a number of viewers at a relay.
type RelayCount struct {
	Relay RelayID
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
