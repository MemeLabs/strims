// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package route53 is the relays' name at Route53. Route53 takes at most 30
// geoproximity records per name and type, so the name holds one per anchor
// (geo.Anchors), each an alias of a name under it that holds a multivalue
// answer record per relay whose location is nearest that anchor: a query
// gets up to eight of the nearest anchor's relays. No record is
// health-checked; the controller unroutes relays that stop serving.
package route53

import (
	"cmp"
	"context"
	"fmt"
	"math"
	"net/netip"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/route53"
	"github.com/aws/aws-sdk-go-v2/service/route53/types"
	"gopkg.in/yaml.v3"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// API is the part of the Route53 client DNS calls.
type API interface {
	ChangeResourceRecordSets(context.Context, *route53.ChangeResourceRecordSetsInput, ...func(*route53.Options)) (*route53.ChangeResourceRecordSetsOutput, error)
	ListResourceRecordSets(context.Context, *route53.ListResourceRecordSetsInput, ...func(*route53.Options)) (*route53.ListResourceRecordSetsOutput, error)
}

// Options say where the name is.
type Options struct {
	// ZoneID is the hosted zone that holds Name.
	ZoneID string
	// Name is the relays' name; it and every name under it are DNS's.
	Name string
	// TTL is the relays' records'; 0 is a minute.
	TTL time.Duration
}

// DNS sets which relays the name answers with.
type DNS struct {
	api      API
	accounts *cloud.Providers
	o        Options
	mu       sync.Mutex
}

var _ fleet.DNS = (*DNS)(nil)

// New is the name o describes, with relays' addresses and locations looked
// up in accounts.
func New(api API, accounts *cloud.Providers, o Options) *DNS {
	o.Name = norm(o.Name)
	if o.TTL <= 0 {
		o.TTL = time.Minute
	}
	return &DNS{api: api, accounts: accounts, o: o}
}

// Open is a Route53 client with the key of an infra config dns entry whose
// driver is route53.
func Open(entry *yaml.Node, opts ...func(*route53.Options)) (*route53.Client, error) {
	var c struct {
		Driver string `yaml:"driver"`
		Key    string `yaml:"key"`
		Secret string `yaml:"secret"`
	}
	if err := cloud.DecodeEntry(entry, &c); err != nil {
		return nil, err
	}
	if c.Driver != "route53" || c.Key == "" || c.Secret == "" {
		return nil, fmt.Errorf("route53: the entry needs driver route53, a key and a secret")
	}
	creds := aws.CredentialsProviderFunc(func(context.Context) (aws.Credentials, error) {
		return aws.Credentials{AccessKeyID: c.Key, SecretAccessKey: c.Secret, Source: "infra config"}, nil
	})
	return route53.New(route53.Options{Region: "us-east-1", Credentials: creds}, opts...), nil
}

// SetRouted adds or removes the relay's records. Removing works whether or
// not its node still exists, and a relay without records is a no-op.
func (d *DNS) SetRouted(ctx context.Context, relay fleet.RelayID, routed bool) error {
	d.mu.Lock()
	defer d.mu.Unlock()
	if routed {
		return d.route(ctx, relay)
	}
	return d.unroute(ctx, relay)
}

// Routed are the relays with a record in place: in the group of the anchor
// nearest their location, which the name's alias of the record's type points
// to. Astray are the relays with a record anywhere else.
func (d *DNS) Routed(ctx context.Context) (routed, astray []fleet.RelayID, err error) {
	d.mu.Lock()
	defer d.mu.Unlock()
	sets, err := d.list(ctx)
	if err != nil {
		return nil, nil, err
	}
	aliased := map[key]bool{}
	for _, s := range sets {
		if d.isAlias(s) {
			aliased[key{norm(aws.ToString(s.AliasTarget.DNSName)), s.Type}] = true
		}
	}
	in, out := map[fleet.RelayID]bool{}, map[fleet.RelayID]bool{}
	for _, s := range sets {
		r, ok := d.memberOf(s)
		switch {
		case !ok:
		case aliased[keyOf(s)] && norm(aws.ToString(s.Name)) == anchorGroup(r.at.degrees()).name(d.o.Name):
			in[r.relay] = true
		default:
			out[r.relay] = true
		}
	}
	return sortedRelays(in), sortedRelays(out), nil
}

func sortedRelays(m map[fleet.RelayID]bool) []fleet.RelayID {
	var ids []fleet.RelayID
	for id := range m {
		ids = append(ids, id)
	}
	slices.SortFunc(ids, func(a, b fleet.RelayID) int {
		return cmp.Or(cmp.Compare(a.Account, b.Account), cmp.Compare(a.Node, b.Node))
	})
	return ids
}

func (d *DNS) route(ctx context.Context, relay fleet.RelayID) error {
	p := d.accounts.Get(relay.Account)
	if p == nil {
		return fmt.Errorf("route53: no account %q: %w", relay.Account, cloud.ErrNotFound)
	}
	n, err := p.Get(ctx, relay.Node)
	if err != nil {
		return fmt.Errorf("route53: %s/%s: %w", relay.Account, relay.Node, err)
	}
	cat, err := p.Catalog(ctx)
	if err != nil {
		return fmt.Errorf("route53: %s catalog: %w", relay.Account, err)
	}
	i := slices.IndexFunc(cat.Locations, func(l cloud.Location) bool { return l.ID == n.Location })
	if i < 0 {
		return fmt.Errorf("route53: %s/%s: no location %q: %w", relay.Account, relay.Node, n.Location, cloud.ErrNotFound)
	}
	lat, lng := cat.Locations[i].Lat, cat.Locations[i].Lng
	g, at := anchorGroup(lat, lng), groupAt(lat, lng)
	var put []types.ResourceRecordSet
	for _, f := range []struct {
		t   types.RRType
		ips []netip.Addr
	}{{types.RRTypeA, n.IPv4}, {types.RRTypeAaaa, n.IPv6}} {
		if len(f.ips) > 0 {
			put = append(put, d.member(g, at, relay, f.t, f.ips[0]))
		}
	}
	if len(put) == 0 {
		return fmt.Errorf("route53: %s/%s has no address", relay.Account, relay.Node)
	}
	sets, err := d.list(ctx)
	if err != nil {
		return err
	}
	var changes []types.Change
	for _, s := range put {
		changes = append(changes, change(types.ChangeActionUpsert, s))
	}
	for _, s := range put {
		changes = append(changes, change(types.ChangeActionUpsert, d.alias(g, s.Type)))
	}
	// Its records anywhere else go: an older anchor table's, or an address
	// type it no longer has.
	changes = append(changes, d.drop(sets, func(s types.ResourceRecordSet, r record) bool {
		return r.relay == relay && !slices.ContainsFunc(put, func(p types.ResourceRecordSet) bool { return sameSet(p, s) })
	}, put)...)
	return d.change(ctx, changes)
}

func (d *DNS) unroute(ctx context.Context, relay fleet.RelayID) error {
	sets, err := d.list(ctx)
	if err != nil {
		return err
	}
	changes := d.drop(sets, func(_ types.ResourceRecordSet, r record) bool { return r.relay == relay }, nil)
	if len(changes) == 0 {
		return nil
	}
	return d.change(ctx, changes)
}

// drop deletes the records of sets that gone picks, and the aliases of the
// groups they leave with no record of the alias's type, given the records
// kept beside them. An alias goes before the last of its records, in the
// same batch.
func (d *DNS) drop(sets []types.ResourceRecordSet, gone func(types.ResourceRecordSet, record) bool, kept []types.ResourceRecordSet) []types.Change {
	left := map[key]int{}
	for _, s := range kept {
		left[keyOf(s)]++
	}
	var dels []types.ResourceRecordSet
	for _, s := range sets {
		if r, ok := d.memberOf(s); ok {
			if gone(s, r) {
				dels = append(dels, s)
			} else {
				left[keyOf(s)]++
			}
		}
	}
	emptied := map[key]bool{}
	for _, s := range dels {
		emptied[keyOf(s)] = left[keyOf(s)] == 0
	}
	var changes []types.Change
	for _, s := range sets {
		if d.isAlias(s) && emptied[key{norm(aws.ToString(s.AliasTarget.DNSName)), s.Type}] {
			changes = append(changes, change(types.ChangeActionDelete, s))
		}
	}
	for _, s := range dels {
		changes = append(changes, change(types.ChangeActionDelete, s))
	}
	return changes
}

func (d *DNS) change(ctx context.Context, cs []types.Change) error {
	_, err := d.api.ChangeResourceRecordSets(ctx, &route53.ChangeResourceRecordSetsInput{
		HostedZoneId: aws.String(d.o.ZoneID),
		ChangeBatch:  &types.ChangeBatch{Changes: cs},
	})
	if err != nil {
		return fmt.Errorf("route53: change: %w", err)
	}
	return nil
}

// list is the record sets at and under the name.
func (d *DNS) list(ctx context.Context) ([]types.ResourceRecordSet, error) {
	in := &route53.ListResourceRecordSetsInput{HostedZoneId: aws.String(d.o.ZoneID), StartRecordName: aws.String(d.o.Name)}
	var sets []types.ResourceRecordSet
	for {
		res, err := d.api.ListResourceRecordSets(ctx, in)
		if err != nil {
			return nil, fmt.Errorf("route53: list: %w", err)
		}
		// Route53 lists names with their labels reversed, so the name's
		// subtree is contiguous from it.
		for _, s := range res.ResourceRecordSets {
			if n := norm(aws.ToString(s.Name)); n != d.o.Name && !strings.HasSuffix(n, "."+d.o.Name) {
				return sets, nil
			}
			sets = append(sets, s)
		}
		if !res.IsTruncated {
			return sets, nil
		}
		in = &route53.ListResourceRecordSetsInput{
			HostedZoneId: aws.String(d.o.ZoneID), StartRecordName: res.NextRecordName,
			StartRecordType: res.NextRecordType, StartRecordIdentifier: res.NextRecordIdentifier,
		}
	}
}

// member is the relay's record in group g, its location at point at.
func (d *DNS) member(g, at group, relay fleet.RelayID, t types.RRType, ip netip.Addr) types.ResourceRecordSet {
	return types.ResourceRecordSet{
		Name: aws.String(g.name(d.o.Name)), Type: t, SetIdentifier: aws.String(relay.Account + "/" + relay.Node + "/" + at.label()),
		MultiValueAnswer: aws.Bool(true), TTL: aws.Int64(int64(d.o.TTL / time.Second)),
		ResourceRecords: []types.ResourceRecord{{Value: aws.String(ip.String())}},
	}
}

func (d *DNS) alias(g group, t types.RRType) types.ResourceRecordSet {
	return types.ResourceRecordSet{
		Name: aws.String(d.o.Name), Type: t, SetIdentifier: aws.String(g.label()),
		GeoProximityLocation: &types.GeoProximityLocation{Coordinates: &types.Coordinates{
			Latitude: aws.String(centi(g.lat)), Longitude: aws.String(centi(g.lng)),
		}},
		AliasTarget: &types.AliasTarget{DNSName: aws.String(g.name(d.o.Name)), HostedZoneId: aws.String(d.o.ZoneID)},
	}
}

// record is what a group's record says: its relay, and the point of the
// relay's location.
type record struct {
	relay fleet.RelayID
	at    group
}

// memberOf reads a group's record.
func (d *DNS) memberOf(s types.ResourceRecordSet) (record, bool) {
	if !aws.ToBool(s.MultiValueAnswer) || !strings.HasSuffix(norm(aws.ToString(s.Name)), "."+d.o.Name) {
		return record{}, false
	}
	a, rest, ok := strings.Cut(aws.ToString(s.SetIdentifier), "/")
	i := strings.LastIndex(rest, "/")
	if !ok || i < 0 {
		return record{}, false
	}
	at, ok := parseLabel(rest[i+1:])
	return record{relay: fleet.RelayID{Account: a, Node: rest[:i]}, at: at}, ok
}

func (d *DNS) isAlias(s types.ResourceRecordSet) bool {
	return s.AliasTarget != nil && norm(aws.ToString(s.Name)) == d.o.Name
}

// group is a point as Route53 places it: its coordinates in hundredths of a
// degree, the precision it takes.
type group struct{ lat, lng int }

func groupAt(lat, lng float64) group {
	return group{int(math.Round(lat * 100)), int(math.Round(lng * 100))}
}

// anchorGroup is the group relays at a point answer from: the anchor's
// nearest it.
func anchorGroup(lat, lng float64) group {
	a := geo.AnchorOf(lat, lng)
	return groupAt(a.Lat, a.Lng)
}

func (g group) degrees() (lat, lng float64) { return float64(g.lat) / 100, float64(g.lng) / 100 }

// parseLabel is the group a label names.
func parseLabel(s string) (group, bool) {
	ns, ew, ok := strings.Cut(s, "-")
	if !ok || len(ns) < 2 || len(ew) < 2 {
		return group{}, false
	}
	lat, err := strconv.Atoi(ns[1:])
	if err != nil || lat < 0 {
		return group{}, false
	}
	lng, err := strconv.Atoi(ew[1:])
	if err != nil || lng < 0 {
		return group{}, false
	}
	switch ns[0] {
	case 'n':
	case 's':
		lat = -lat
	default:
		return group{}, false
	}
	switch ew[0] {
	case 'e':
	case 'w':
		lng = -lng
	default:
		return group{}, false
	}
	return group{lat, lng}, true
}

func (g group) label() string {
	ns, ew, lat, lng := "n", "e", g.lat, g.lng
	if lat < 0 {
		ns, lat = "s", -lat
	}
	if lng < 0 {
		ew, lng = "w", -lng
	}
	return fmt.Sprintf("%s%d-%s%d", ns, lat, ew, lng)
}

func (g group) name(under string) string { return g.label() + "." + under }

// centi is v hundredths in decimal.
func centi(v int) string {
	sign := ""
	if v < 0 {
		sign, v = "-", -v
	}
	return fmt.Sprintf("%s%d.%02d", sign, v/100, v%100)
}

type key struct {
	name string
	t    types.RRType
}

func keyOf(s types.ResourceRecordSet) key { return key{norm(aws.ToString(s.Name)), s.Type} }

func sameSet(a, b types.ResourceRecordSet) bool {
	return keyOf(a) == keyOf(b) && aws.ToString(a.SetIdentifier) == aws.ToString(b.SetIdentifier)
}

func change(a types.ChangeAction, s types.ResourceRecordSet) types.Change {
	return types.Change{Action: a, ResourceRecordSet: &s}
}

func norm(name string) string { return strings.ToLower(strings.TrimSuffix(name, ".")) }
