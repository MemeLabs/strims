// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package demand is the fleet sim's demand: streams, and their viewers by
// city and class, tick by tick.
package demand

import (
	"time"

	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// Client is a viewer's player.
type Client uint8

const (
	Browser Client = iota
	Native
)

func (c Client) String() string {
	if c == Native {
		return "native"
	}
	return "browser"
}

// Class is how a viewer connects.
type Class struct {
	Access geo.Access
	Client Client
}

// Ingress is how a stream reaches its swarm.
type Ingress uint8

const (
	// HomeSeed is the streamer's own node seeding the swarm.
	HomeSeed Ingress = iota
	// CloudIngress is a relay taking the streamer's push and seeding.
	CloudIngress
)

func (i Ingress) String() string {
	if i == CloudIngress {
		return "cloud"
	}
	return "home"
}

// Stream is one broadcast.
type Stream struct {
	ID      int
	Channel int
	Home    geo.City
	Ingress Ingress
	// SeedUpMbps is a home seed's uplink.
	SeedUpMbps  float64
	BitrateMbps float64
	// PeakViewers is the stream's expected viewers at its peak.
	PeakViewers float64
	// Start and End are ticks: the stream is live in [Start, End).
	Start, End int
}

// Cohort is a stream's viewers in a city of a class.
type Cohort struct {
	Stream int
	City   geo.City
	Class  Class
}

// Count is a number of a cohort's viewers.
type Count struct {
	Cohort
	N int
}

// Step is a tick's changes: leaves apply before joins.
type Step struct {
	Joins  []Count
	Leaves []Count
}

// Trace is a run's demand.
type Trace struct {
	Start   time.Time
	Tick    time.Duration
	Streams []Stream
	// Steps has a step per tick and one past the last, for the last leaves.
	Steps []Step
}

// Ticks is the number of ticks the trace covers.
func (t *Trace) Ticks() int { return len(t.Steps) - 1 }

// Time is when tick k starts.
func (t *Trace) Time(k int) time.Time { return t.Start.Add(time.Duration(k) * t.Tick) }

// Load is a tick's viewers and the stream rate they take, by city.
type Load struct {
	Viewers []int
	Mbps    []float64
}

// Rollup is each tick's load once its step applies.
func Rollup(t *Trace) []Load {
	viewers := make([]int, len(geo.Cities))
	mbps := make([]float64, len(geo.Cities))
	out := make([]Load, len(t.Steps))
	for k, s := range t.Steps {
		for _, c := range s.Leaves {
			viewers[c.City] -= c.N
			mbps[c.City] -= float64(c.N) * t.Streams[c.Stream].BitrateMbps
		}
		for _, c := range s.Joins {
			viewers[c.City] += c.N
			mbps[c.City] += float64(c.N) * t.Streams[c.Stream].BitrateMbps
		}
		out[k] = Load{Viewers: append([]int(nil), viewers...), Mbps: append([]float64(nil), mbps...)}
	}
	return out
}
