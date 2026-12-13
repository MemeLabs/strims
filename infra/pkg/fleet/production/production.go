// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package production is the fleet the reconciler runs in production: the
// nodes the vendor accounts hold under the fleet's name, the relays' name at
// Route53, and the relays themselves.
package production

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"maps"
	"math/rand/v2"
	"regexp"
	"slices"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/reconcile"
	"github.com/MemeLabs/strims/infra/pkg/fleet/route53"
)

// Relays are what only the relays know and do: their reports, and the
// swarms they carry.
type Relays interface {
	fleet.SwarmControl
	// Report is each relay's own part of its report (Serving, EgressMbps,
	// Swarms and Ingress) and the live swarms.
	Report(ctx context.Context) ([]fleet.RelayReport, []fleet.SwarmReport, error)
}

// Options are the fleet's settings.
type Options struct {
	// Fleet names the fleet: lower-case letters and digits, a letter
	// first. Its nodes' names at the vendors begin "<Fleet>-".
	Fleet string
	// ZoneID is the relay zone's hosted zone and Zone its name; the relays'
	// name is edge.<Zone>.
	ZoneID, Zone string
	// Price is what a bad viewer-minute costs.
	Price cloud.Money
	// Now is the clock; nil is time.Now.
	Now func() time.Time
	// Rand is the controller's random stream; nil is one randomly seeded.
	Rand *rand.Rand
}

// World is the production fleet. Refresh reads it; the rest is what the
// reconciler asks of it.
type World struct {
	o        Options
	accounts *cloud.Providers
	dns      *route53.DNS
	relays   Relays
	t        *fleet.Telemetry
	// nodes are each account's last listing.
	nodes map[string][]*cloud.Node
	// routed and astray are the DNS's last reading.
	routed, astray []fleet.RelayID
	// reports and swarms are the relays' last.
	reports []fleet.RelayReport
	swarms  []fleet.SwarmReport
}

var _ reconcile.World = (*World)(nil)

var fleetName = regexp.MustCompile(`^[a-z][a-z0-9]*$`)

// New is the fleet o names, bought through accounts, its name at Route53
// through api, and relays.
func New(accounts *cloud.Providers, api route53.API, relays Relays, o Options) (*World, error) {
	switch {
	case !fleetName.MatchString(o.Fleet):
		return nil, fmt.Errorf("production: fleet %q isn't lower-case letters and digits, a letter first", o.Fleet)
	case o.ZoneID == "" || o.Zone == "":
		return nil, errors.New("production: no relay zone")
	case relays == nil:
		return nil, errors.New("production: no relays")
	}
	if o.Now == nil {
		o.Now = time.Now
	}
	if o.Rand == nil {
		o.Rand = rand.New(rand.NewPCG(rand.Uint64(), rand.Uint64()))
	}
	s := scope(accounts, o.Fleet+"-")
	return &World{
		o: o, accounts: s, relays: relays, t: &fleet.Telemetry{}, nodes: map[string][]*cloud.Node{},
		dns: route53.New(api, s, route53.Options{ZoneID: o.ZoneID, Name: "edge." + o.Zone}),
	}, nil
}

// Refresh reads the fleet into the telemetry: the accounts' nodes of the
// fleet, booting and deleting ones included, the name's records and the
// relays' reports. A source that fails keeps its last reading and its error
// is returned; an account whose listing failed makes no strays.
func (w *World) Refresh(ctx context.Context) error {
	now := w.o.Now()
	var errs []error
	listed, err := cloud.Gather(ctx, w.accounts.List, func(ctx context.Context, p cloud.Provider) ([]*cloud.Node, error) {
		return p.List(ctx)
	})
	if err != nil {
		errs = append(errs, err)
	}
	maps.Copy(w.nodes, listed)
	if routed, astray, err := w.dns.Routed(ctx); err != nil {
		errs = append(errs, err)
	} else {
		w.routed, w.astray = routed, astray
	}
	if reports, swarms, err := w.relays.Report(ctx); err != nil {
		errs = append(errs, fmt.Errorf("production: the relays' reports: %w", err))
	} else {
		w.reports, w.swarms = reports, swarms
	}

	records := map[fleet.RelayID]bool{}
	for _, id := range slices.Concat(w.routed, w.astray) {
		records[id] = true
	}
	own := map[fleet.RelayID]*fleet.RelayReport{}
	for i := range w.reports {
		own[w.reports[i].ID] = &w.reports[i]
	}
	t := &fleet.Telemetry{AsOf: now, Swarms: w.swarms}
	nodes := map[fleet.RelayID]bool{}
	for _, p := range w.accounts.List {
		ns := slices.SortedFunc(slices.Values(w.nodes[p.Name()]), func(a, b *cloud.Node) int { return cmp.Compare(a.ID, b.ID) })
		for _, n := range ns {
			id := fleet.RelayID{Account: p.Name(), Node: n.ID}
			nodes[id] = true
			r := fleet.RelayReport{
				ID: id, Name: n.Name, Location: n.Location, Plan: n.Plan, State: n.State, CreatedAt: n.CreatedAt,
				PaidThrough: n.PaidThrough, Routed: records[id],
			}
			if o := own[id]; o != nil {
				r.Serving, r.EgressMbps, r.Swarms, r.Ingress = o.Serving, o.EgressMbps, o.Swarms, o.Ingress
			}
			t.Relays = append(t.Relays, r)
		}
	}
	strays := map[fleet.RelayID]bool{}
	for _, id := range w.astray {
		strays[id] = true
	}
	for _, id := range w.routed {
		_, fresh := listed[id.Account]
		if w.accounts.Get(id.Account) == nil || fresh && !nodes[id] {
			strays[id] = true
		}
	}
	t.Strays = slices.SortedFunc(maps.Keys(strays), func(a, b fleet.RelayID) int {
		return cmp.Or(cmp.Compare(a.Account, b.Account), cmp.Compare(a.Node, b.Node))
	})
	w.t = t
	return errors.Join(errs...)
}

func (w *World) Now() time.Time { return w.o.Now() }

// Accounts are the accounts as the fleet holds them: only its own nodes
// exist, named without the fleet's prefix.
func (w *World) Accounts() *cloud.Providers { return w.accounts }

// Telemetry is the last Refresh's.
func (w *World) Telemetry() *fleet.Telemetry { return w.t }
func (w *World) Swarms() fleet.SwarmControl  { return w.relays }
func (w *World) DNS() fleet.DNS              { return w.dns }
func (w *World) Price() cloud.Money          { return w.o.Price }
func (w *World) Rand() *rand.Rand            { return w.o.Rand }
func (w *World) Oracle() fleet.Oracle        { return nil }
