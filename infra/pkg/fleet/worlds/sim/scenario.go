// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package sim

import (
	"bytes"
	"embed"
	"fmt"
	"io/fs"
	"os"
	"slices"
	"strings"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet/demand"
	"gopkg.in/yaml.v3"
)

// Scenario is a run's demand, market and model knobs.
type Scenario struct {
	Name   string        `yaml:"name"`
	Demand demand.Params `yaml:"demand"`
	Market Market        `yaml:"market"`
	Swarm  Swarm         `yaml:"swarm"`
	Fleet  Fleet         `yaml:"fleet"`
	// Price is what a bad viewer-minute costs, in the snapshot's base
	// currency.
	Price   float64       `yaml:"price"`
	Initial []InitialNode `yaml:"initial"`
	Actions Actions       `yaml:"actions"`
}

// Actions are how the fleet's levers fail, by kind.
type Actions struct {
	Create   Fault `yaml:"create"`
	Delete   Fault `yaml:"delete"`
	Assign   Fault `yaml:"assign"`
	Unassign Fault `yaml:"unassign"`
	// Route is a route's or an unroute's.
	Route Fault `yaml:"route"`
}

// Fault is how a lever's calls go wrong, each call drawn on its own.
type Fault struct {
	// Delay is how long an assign, unassign or route takes to land, at the
	// first tick after it.
	Delay time.Duration `yaml:"delay"`
	// Fail is the share of calls that error with no effect.
	Fail float64 `yaml:"fail"`
	// Lost is the share of assigns, unassigns and routes that return no
	// error and have no effect.
	Lost float64 `yaml:"lost"`
	// Ambiguous is the share of calls that error after their effect.
	Ambiguous float64 `yaml:"ambiguous"`
}

// Market is the vendors' side.
type Market struct {
	// Snapshot names a snapshot in infra/pkg/cloud/snapshots; empty is the
	// latest.
	Snapshot string `yaml:"snapshot"`
	// Accounts are the snapshot accounts the run sells; empty is all.
	Accounts []string `yaml:"accounts"`
	// LeadTime is the create-to-running time of offers without a measured
	// one, by plan kind.
	LeadTime map[cloud.PlanKind]LeadTime `yaml:"lead_time"`
	SoldOut  SoldOut                     `yaml:"sold_out"`
	Outages  []Outage                    `yaml:"outages"`
	// Instances caps each named account's nodes beside the snapshot's
	// quotas.
	Instances map[string]int `yaml:"instances"`
	// MTBF is a node's mean time to fail; 0 is never.
	MTBF time.Duration `yaml:"mtbf"`
	// NICDerate is an unmeasured plan's relay egress over its NIC's.
	NICDerate float64 `yaml:"nic_derate"`
	// MbpsPerCPU is the relay egress of a plan with neither a measurement
	// nor a published NIC.
	MbpsPerCPU float64 `yaml:"mbps_per_cpu"`
	// DeleteTime is how long a deleted node takes to go.
	DeleteTime time.Duration `yaml:"delete_time"`
}

// LeadTime is a lognormal lead time by its median and 95th percentile.
type LeadTime struct {
	P50 time.Duration `yaml:"p50"`
	P95 time.Duration `yaml:"p95"`
}

// SoldOut makes every offer alternate between orderable and sold out.
type SoldOut struct {
	MeanAvailable time.Duration `yaml:"mean_available"`
	MeanSoldOut   time.Duration `yaml:"mean_sold_out"`
}

// Outage is an account's outage at a location, of a plan or of every
// plan, for a span from the run's start.
type Outage struct {
	// Kind is sold_out (the default: its offers can't be ordered), api
	// (every call to the account errors), stuck (its creates never run),
	// dark (its created nodes never serve) or blackout (its running nodes
	// stop serving).
	Kind     string        `yaml:"kind"`
	Account  string        `yaml:"account"`
	Location string        `yaml:"location"`
	Plan     string        `yaml:"plan"`
	From     time.Duration `yaml:"from"`
	To       time.Duration `yaml:"to"`
}

// Swarm is the delivery model's knobs.
type Swarm struct {
	// ViewerUpload is what a viewer uploads, in bitrates, by client.
	ViewerUpload struct {
		Browser float64 `yaml:"browser"`
		Native  float64 `yaml:"native"`
	} `yaml:"viewer_upload"`
	// UplinkUse is the share of its uplink a viewer or seed at home
	// uploads at most.
	UplinkUse float64 `yaml:"uplink_use"`
	// RelayUse is the share of its capacity a relay uploads at most.
	RelayUse float64 `yaml:"relay_use"`
	// EtaRTT is the round trip at which a path carries half as well.
	EtaRTT time.Duration `yaml:"eta_rtt"`
	// Stall is the share of minutes stalled at a supply over demand:
	// logistics falling through 1/2 at Knee with Width, for all minutes
	// but Tail.Share, and at Tail.Knee with Tail.Width for those.
	Stall struct {
		Knee  float64 `yaml:"knee"`
		Width float64 `yaml:"width"`
		Tail  struct {
			Share float64 `yaml:"share"`
			Knee  float64 `yaml:"knee"`
			Width float64 `yaml:"width"`
		} `yaml:"tail"`
	} `yaml:"stall"`
	// Shortfall is the share of the stream a viewer may miss before its
	// minutes are bad.
	Shortfall float64 `yaml:"shortfall"`
	// Reconnect is the bad time a viewer's relink costs after its supplier
	// leaves the swarm, closing its links; ReconnectAbrupt after its
	// supplier fails or is deleted.
	Reconnect       time.Duration `yaml:"reconnect"`
	ReconnectAbrupt time.Duration `yaml:"reconnect_abrupt"`
	// PushReconnect is a streamer's re-push after its ingress goes.
	PushReconnect time.Duration `yaml:"push_reconnect"`
	// Buffer is what a player holds before it plays.
	Buffer       time.Duration `yaml:"buffer"`
	SearchSettle time.Duration `yaml:"search_settle"`
	DialTimeout  time.Duration `yaml:"dial_timeout"`
	// Chunk is a chunk's duration, a hop's store-and-forward delay.
	Chunk time.Duration `yaml:"chunk"`
}

// Fleet is the relays' knobs.
type Fleet struct {
	DNSTTL      time.Duration `yaml:"dns_ttl"`
	ReportDelay time.Duration `yaml:"report_delay"`
	// Boot is a running node's time to serve.
	Boot time.Duration `yaml:"boot"`
	// MaxSwarms is the swarms a relay is assigned at most.
	MaxSwarms int `yaml:"max_swarms"`
	// RestartEvery is the mean time between the controller's restarts,
	// the reconciler's with it; 0 is never.
	RestartEvery time.Duration `yaml:"restart_every"`
}

// InitialNode is a relay serving from the run's start.
type InitialNode struct {
	Account  string `yaml:"account"`
	Location string `yaml:"location"`
	Plan     string `yaml:"plan"`
	Term     string `yaml:"term"`
	Routed   bool   `yaml:"routed"`
}

//go:embed scenarios/*.yaml
var scenarios embed.FS

// Scenarios lists the embedded scenarios.
func Scenarios() []string {
	es, _ := fs.ReadDir(scenarios, "scenarios")
	var names []string
	for _, e := range es {
		names = append(names, strings.TrimSuffix(e.Name(), ".yaml"))
	}
	slices.Sort(names)
	return names
}

// LoadScenario reads an embedded scenario by name, or a file by path.
func LoadScenario(nameOrPath string) (*Scenario, error) {
	b, err := scenarios.ReadFile("scenarios/" + nameOrPath + ".yaml")
	if err != nil {
		if b, err = os.ReadFile(nameOrPath); err != nil {
			return nil, fmt.Errorf("sim: no scenario %q", nameOrPath)
		}
	}
	return ParseScenario(b)
}

// ParseScenario decodes a scenario, refusing unknown keys, and fills its
// defaults.
func ParseScenario(b []byte) (*Scenario, error) {
	d := yaml.NewDecoder(bytes.NewReader(b))
	d.KnownFields(true)
	var sc Scenario
	if err := d.Decode(&sc); err != nil {
		return nil, fmt.Errorf("sim: scenario: %w", err)
	}
	sc.defaults()
	if err := sc.Demand.Validate(); err != nil {
		return nil, err
	}
	for _, o := range sc.Market.Outages {
		switch o.Kind {
		case "", "sold_out", "stuck", "dark", "blackout":
		case "api":
			if o.Location != "" || o.Plan != "" {
				return nil, fmt.Errorf("sim: scenario: an api outage of %s at a location or of a plan", o.Account)
			}
		default:
			return nil, fmt.Errorf("sim: scenario: outage kind %q", o.Kind)
		}
	}
	a := sc.Actions
	for _, f := range []Fault{a.Create, a.Delete} {
		if f.Delay != 0 || f.Lost != 0 {
			return nil, fmt.Errorf("sim: scenario: a create or a delete has no delay or lost share")
		}
	}
	for _, f := range []Fault{a.Create, a.Delete, a.Assign, a.Unassign, a.Route} {
		if f.Delay < 0 || f.Fail < 0 || f.Lost < 0 || f.Ambiguous < 0 || f.Fail+f.Lost+f.Ambiguous > 1 {
			return nil, fmt.Errorf("sim: scenario: an action's fault %+v", f)
		}
	}
	return &sc, nil
}

func or[T comparable](v *T, d T) {
	var zero T
	if *v == zero {
		*v = d
	}
}

func (sc *Scenario) defaults() {
	m := &sc.Market
	if m.LeadTime == nil {
		m.LeadTime = map[cloud.PlanKind]LeadTime{}
	}
	if _, ok := m.LeadTime[cloud.KindCloud]; !ok {
		m.LeadTime[cloud.KindCloud] = LeadTime{P50: 90 * time.Second, P95: 5 * time.Minute}
	}
	if _, ok := m.LeadTime[cloud.KindMetal]; !ok {
		m.LeadTime[cloud.KindMetal] = LeadTime{P50: 48 * time.Hour, P95: 7 * 24 * time.Hour}
	}
	or(&m.NICDerate, 0.5)
	or(&m.MbpsPerCPU, 100)
	or(&m.DeleteTime, time.Minute)

	s := &sc.Swarm
	or(&s.ViewerUpload.Browser, 0.5)
	or(&s.ViewerUpload.Native, 1.5)
	or(&s.UplinkUse, 0.72)
	or(&s.RelayUse, 0.92)
	or(&s.EtaRTT, 120*time.Millisecond)
	or(&s.Stall.Knee, 0.96)
	or(&s.Stall.Width, 0.035)
	or(&s.Stall.Tail.Share, 0.11)
	or(&s.Stall.Tail.Knee, 1.31)
	or(&s.Stall.Tail.Width, 0.13)
	or(&s.Shortfall, 0.095)
	or(&s.Reconnect, 61*time.Second)
	or(&s.ReconnectAbrupt, 100*time.Second)
	or(&s.PushReconnect, 20*time.Second)
	or(&s.Buffer, time.Second)
	or(&s.SearchSettle, 2*time.Second)
	or(&s.DialTimeout, 10*time.Second)
	or(&s.Chunk, 250*time.Millisecond)

	f := &sc.Fleet
	or(&f.DNSTTL, time.Minute)
	or(&f.ReportDelay, 30*time.Second)
	or(&f.Boot, time.Minute)
	or(&f.MaxSwarms, 8)
}
