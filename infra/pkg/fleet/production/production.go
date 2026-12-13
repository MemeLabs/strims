// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package production is the fleet the reconciler runs in production: the
// nodes the vendor accounts hold under the fleet's name, the relays' names at
// Route53, and the relays themselves.
package production

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"maps"
	"math/rand/v2"
	"net/netip"
	"regexp"
	"slices"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/reconcile"
	"github.com/MemeLabs/strims/infra/pkg/fleet/route53"
)

// Relays are what only the relays know and do: their reports, the swarms
// they carry, and their sign-ins.
type Relays interface {
	fleet.SwarmControl
	// Report reads the relays of nodes, the fleet's nodes the accounts
	// list. With complete, nodes are every account's.
	Report(ctx context.Context, nodes []Node, complete bool) (*Reading, error)
	// Unlock signs the relay of node in.
	Unlock(ctx context.Context, node Node) error
	// Forget deletes l's devices and cluster node.
	Forget(ctx context.Context, l fleet.Leftover) error
}

// Node is one of the fleet's nodes as an account lists it.
type Node struct {
	ID fleet.RelayID
	// Name is its name: its cluster node's, and its own DNS label in the
	// zone. At its vendor it is "relay-<Env>-" and Name.
	Name string
	IPs  []netip.Addr
}

// Reading is what the relays report. A reading returned with an error
// lacks what the error names.
type Reading struct {
	// Relays are each relay's own part of its report: Serving, Locked,
	// EgressMbps, Swarms and Ingress.
	Relays []fleet.RelayReport
	Swarms []fleet.SwarmReport
	// Leftovers are what relays no longer listed left in the cluster and
	// the profile's devices, only from a complete listing.
	Leftovers []fleet.Leftover
}

// Options are the fleet's settings.
type Options struct {
	// Env names the fleet's environment, as tofu does: lower-case letters
	// and digits, a letter first. Its nodes' names at the vendors begin
	// "relay-" Env "-", so envs can share an account.
	Env string
	// ZoneID is the relay zone's hosted zone and Zone its name. Zone's own
	// name routes viewers to their nearest relays, and each relay's own
	// name is its Name under it.
	ZoneID, Zone string
	// Price is what a bad viewer-minute costs.
	Price cloud.Money
	// Now is the clock; nil is time.Now.
	Now func() time.Time
	// Rand is the controller's random stream; nil is one randomly seeded.
	Rand *rand.Rand
	// Boot is what the fleet's nodes boot from.
	Boot Boot
}

// Boot is what the fleet's nodes boot from, added to each buy's spec.
type Boot struct {
	// UserData is their user data, each @NODE_NAME@ in it replaced by the
	// node's Name.
	UserData string
	SSHKeys  []string
	Labels   map[string]string
}

// World is the production fleet. Refresh reads it; the rest is what the
// reconciler asks of it.
type World struct {
	o        Options
	accounts *cloud.Providers
	dns      *route53.DNS
	names    *route53.Names
	relays   Relays
	t        *fleet.Telemetry
	// nodes are each account's last listing.
	nodes map[string][]*cloud.Node
	// routed and astray are the DNS's last reading.
	routed, astray []fleet.RelayID
	// labels are the names' last reading.
	labels map[string][]netip.Addr
	// reports and swarms are the relays' last.
	reports []fleet.RelayReport
	swarms  []fleet.SwarmReport
}

var (
	_ reconcile.World = (*World)(nil)
	_ fleet.Lifecycle = (*World)(nil)
)

var envName = regexp.MustCompile(`^[a-z][a-z0-9]*$`)

// New is the fleet o names, bought through accounts, its names at Route53
// through api, and relays.
func New(accounts *cloud.Providers, api route53.API, relays Relays, o Options) (*World, error) {
	switch {
	case !envName.MatchString(o.Env):
		return nil, fmt.Errorf("production: env %q isn't lower-case letters and digits, a letter first", o.Env)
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
	s := scope(accounts, "relay-"+o.Env+"-", o.Boot)
	return &World{
		o: o, accounts: s, relays: relays, t: &fleet.Telemetry{}, nodes: map[string][]*cloud.Node{},
		dns:   route53.New(api, s, route53.Options{ZoneID: o.ZoneID, Name: o.Zone}),
		names: route53.NewNames(api, route53.NamesOptions{ZoneID: o.ZoneID, Zone: o.Zone}),
	}, nil
}

// Refresh reads the fleet into the telemetry: the accounts' nodes of the
// fleet, booting and deleting ones included, the names' records and the
// relays' reports. A source that fails keeps its last reading and its error
// is returned; an account whose listing failed makes no strays, and
// leftovers come only from fresh readings of every account.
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
	complete := len(listed) == len(w.accounts.List)
	if routed, astray, err := w.dns.Routed(ctx); err != nil {
		errs = append(errs, err)
	} else {
		w.routed, w.astray = routed, astray
	}
	labels, nerr := w.names.Read(ctx)
	if nerr != nil {
		errs = append(errs, nerr)
	} else {
		w.labels = labels
	}
	var listing []Node
	for _, p := range w.accounts.List {
		for _, n := range w.nodes[p.Name()] {
			listing = append(listing, w.node(p.Name(), n))
		}
	}
	slices.SortFunc(listing, func(a, b Node) int { return cmp.Compare(a.Name, b.Name) })
	var leftovers []fleet.Leftover
	reading, rerr := w.relays.Report(ctx, listing, complete)
	if rerr != nil {
		errs = append(errs, fmt.Errorf("production: the relays' reports: %w", rerr))
	}
	if reading != nil {
		w.reports, w.swarms, leftovers = reading.Relays, reading.Swarms, reading.Leftovers
	}
	if complete && nerr == nil {
		live := map[string]bool{}
		for _, n := range listing {
			live[n.Name] = true
		}
		for label := range labels {
			if !live[label] {
				leftovers = append(leftovers, fleet.Leftover{Name: label, Records: true})
			}
		}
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
				r.Serving, r.Locked, r.EgressMbps, r.Swarms, r.Ingress = o.Serving, o.Locked, o.EgressMbps, o.Swarms, o.Ingress
			}
			if as, ok := w.labels[n.Name]; ok {
				r.Named = slices.Equal(as, route53.Firsts(slices.Concat(n.IPv4, n.IPv6)))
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
	t.Leftovers = merge(leftovers)
	w.t = t
	return errors.Join(errs...)
}

// merge is leftovers with one per name, by name.
func merge(leftovers []fleet.Leftover) []fleet.Leftover {
	byName := map[string]*fleet.Leftover{}
	for _, l := range leftovers {
		m := byName[l.Name]
		if m == nil {
			m = &fleet.Leftover{Name: l.Name}
			byName[l.Name] = m
		}
		m.Devices = append(m.Devices, l.Devices...)
		m.Node = m.Node || l.Node
		m.Records = m.Records || l.Records
	}
	var out []fleet.Leftover
	for _, name := range slices.Sorted(maps.Keys(byName)) {
		m := byName[name]
		slices.Sort(m.Devices)
		m.Devices = slices.Compact(m.Devices)
		out = append(out, *m)
	}
	return out
}

// node is an account's listed node as the relays know it.
func (w *World) node(account string, n *cloud.Node) Node {
	return Node{
		ID:   fleet.RelayID{Account: account, Node: n.ID},
		Name: n.Name,
		IPs:  slices.Concat(n.IPv4, n.IPv6),
	}
}

// listed is relay's node in its account's last listing.
func (w *World) listed(relay fleet.RelayID) (Node, error) {
	if w.accounts.Get(relay.Account) != nil {
		for _, n := range w.nodes[relay.Account] {
			if n.ID == relay.Node {
				return w.node(relay.Account, n), nil
			}
		}
	}
	return Node{}, fmt.Errorf("production: %s/%s isn't listed: %w", relay.Account, relay.Node, cloud.ErrNotFound)
}

// Unlock signs relay in.
func (w *World) Unlock(ctx context.Context, relay fleet.RelayID) error {
	n, err := w.listed(relay)
	if err != nil {
		return err
	}
	return w.relays.Unlock(ctx, n)
}

// SetNamed gives each relay its own name: its Name under the zone, at its
// first address of each family.
func (w *World) SetNamed(ctx context.Context, relays []fleet.RelayID) (failed map[fleet.RelayID]error, err error) {
	put := map[string][]netip.Addr{}
	for _, id := range relays {
		n, err := w.listed(id)
		if err == nil && len(n.IPs) == 0 {
			err = fmt.Errorf("production: %s/%s has no address", id.Account, id.Node)
		}
		if err != nil {
			if failed == nil {
				failed = map[fleet.RelayID]error{}
			}
			failed[id] = err
			continue
		}
		put[n.Name] = n.IPs
	}
	if len(put) == 0 {
		return failed, nil
	}
	return failed, w.names.Set(ctx, put, nil)
}

// Forget deletes what l names.
func (w *World) Forget(ctx context.Context, l fleet.Leftover) error {
	if !relayName(l.Name) {
		return fmt.Errorf("production: %q isn't a relay's name", l.Name)
	}
	var errs []error
	if len(l.Devices) > 0 || l.Node {
		errs = append(errs, w.relays.Forget(ctx, l))
	}
	if l.Records {
		errs = append(errs, w.names.Set(ctx, nil, []string{l.Name}))
	}
	return errors.Join(errs...)
}

func (w *World) Now() time.Time { return w.o.Now() }

// Accounts are the accounts as the fleet holds them: only its own nodes
// exist, named without their prefix at the vendor.
func (w *World) Accounts() *cloud.Providers { return w.accounts }

// Telemetry is the last Refresh's.
func (w *World) Telemetry() *fleet.Telemetry { return w.t }
func (w *World) Swarms() fleet.SwarmControl  { return w.relays }
func (w *World) DNS() fleet.DNS              { return w.dns }
func (w *World) Lifecycle() fleet.Lifecycle  { return w }
func (w *World) Price() cloud.Money          { return w.o.Price }
func (w *World) Rand() *rand.Rand            { return w.o.Rand }
func (w *World) Oracle() fleet.Oracle        { return nil }
