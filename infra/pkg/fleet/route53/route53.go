// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package route53 is the relays' name at Route53. Route53 takes at most 30
// geoproximity records per name and type, so the name holds one per anchor
// (geo.Anchors), each an alias of a name under it that holds a multivalue
// answer record per relay whose location is nearest that anchor: a query
// gets up to eight of the nearest anchor's relays. No record is
// health-checked; the controller unroutes relays that stop serving.
//
// The name may be its zone's apex, the groups' names then beside the relays'
// own (Names). The controller owns every record at and under the name; DNS
// reads and writes only the aliases at it and the groups' records. DNS keeps a
// snapshot of them, from one listing and the changes it has made since, and
// diffs each update against it.
package route53

import (
	"cmp"
	"context"
	"fmt"
	"maps"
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

// DefaultTTL is the relays' records' TTL when Options gives none.
const DefaultTTL = time.Minute

// Options say where the name is.
type Options struct {
	// ZoneID is the hosted zone that holds Name.
	ZoneID string
	// Name is the relays' name; it and every name under it are DNS's.
	Name string
	// TTL is the relays' records'; 0 is DefaultTTL.
	TTL time.Duration
}

// DNS sets which relays the name answers with.
type DNS struct {
	api      API
	accounts *cloud.Providers
	o        Options
	mu       sync.Mutex
	// snapshot is the name's records as the last listing and the changes
	// since left them; nil until listed, and after an update fails twice.
	snapshot map[setKey]types.ResourceRecordSet
}

var _ fleet.DNS = (*DNS)(nil)

// New is the name o describes, with relays' addresses and locations looked
// up in accounts.
func New(api API, accounts *cloud.Providers, o Options) *DNS {
	o.Name = norm(o.Name)
	if o.TTL <= 0 {
		o.TTL = DefaultTTL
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

// SetRouted routes each relay routed maps to true and unroutes each it maps
// to false. A routed relay's records go to its anchor's group, and any it has
// elsewhere go; unrouting works whether or not the relay's node still exists,
// and a relay without records is a no-op. Failed are the relays it couldn't
// look up, left as they were. An update Route53 rejects is rebuilt from a
// fresh listing and sent again; err is a second rejection, after which the
// next update lists first.
func (d *DNS) SetRouted(ctx context.Context, routed map[fleet.RelayID]bool) (failed map[fleet.RelayID]error, err error) {
	d.mu.Lock()
	defer d.mu.Unlock()
	gone := map[fleet.RelayID]bool{}
	var put []types.ResourceRecordSet
	for _, id := range sortedRelays(routed) {
		if routed[id] {
			rs, err := d.records(ctx, id)
			if err != nil {
				if failed == nil {
					failed = map[fleet.RelayID]error{}
				}
				failed[id] = err
				continue
			}
			put = append(put, rs...)
		}
		gone[id] = true
	}
	for try := 0; ; try++ {
		if err := d.load(ctx); err != nil {
			return failed, err
		}
		reqs, err := d.plan(gone, put)
		if err != nil {
			return failed, err
		}
		if err = d.send(ctx, reqs); err == nil {
			return failed, nil
		}
		d.snapshot = nil
		if try == 1 || ctx.Err() != nil {
			return failed, err
		}
	}
}

// Routed are the relays with a record in place: in the group of the anchor
// nearest their location, which the name's alias of the record's type points
// to. Astray are the relays with a record anywhere else.
func (d *DNS) Routed(ctx context.Context) (routed, astray []fleet.RelayID, err error) {
	d.mu.Lock()
	defer d.mu.Unlock()
	if err := d.load(ctx); err != nil {
		return nil, nil, err
	}
	aliased := map[key]bool{}
	for _, s := range d.snapshot {
		if d.isAlias(s) {
			aliased[key{norm(aws.ToString(s.AliasTarget.DNSName)), s.Type}] = true
		}
	}
	in, out := map[fleet.RelayID]bool{}, map[fleet.RelayID]bool{}
	for _, s := range d.snapshot {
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

// records are the relay's records in its anchor's group: an A and an AAAA
// record for the first address of each family it has.
func (d *DNS) records(ctx context.Context, relay fleet.RelayID) ([]types.ResourceRecordSet, error) {
	p := d.accounts.Get(relay.Account)
	if p == nil {
		return nil, fmt.Errorf("route53: no account %q: %w", relay.Account, cloud.ErrNotFound)
	}
	n, err := p.Get(ctx, relay.Node)
	if err != nil {
		return nil, fmt.Errorf("route53: %s/%s: %w", relay.Account, relay.Node, err)
	}
	cat, err := p.Catalog(ctx)
	if err != nil {
		return nil, fmt.Errorf("route53: %s catalog: %w", relay.Account, err)
	}
	i := slices.IndexFunc(cat.Locations, func(l cloud.Location) bool { return l.ID == n.Location })
	if i < 0 {
		return nil, fmt.Errorf("route53: %s/%s: no location %q: %w", relay.Account, relay.Node, n.Location, cloud.ErrNotFound)
	}
	lat, lng := cat.Locations[i].Lat, cat.Locations[i].Lng
	g, at := anchorGroup(lat, lng), groupAt(lat, lng)
	var rs []types.ResourceRecordSet
	for _, f := range []struct {
		t   types.RRType
		ips []netip.Addr
	}{{types.RRTypeA, n.IPv4}, {types.RRTypeAaaa, n.IPv6}} {
		if len(f.ips) > 0 {
			rs = append(rs, d.member(g, at, relay, f.t, f.ips[0]))
		}
	}
	if len(rs) == 0 {
		return nil, fmt.Errorf("route53: %s/%s has no address", relay.Account, relay.Node)
	}
	return rs, nil
}

// load lists the name's records into the snapshot, unless it holds them.
func (d *DNS) load(ctx context.Context) error {
	if d.snapshot != nil {
		return nil
	}
	sets, err := d.list(ctx)
	if err != nil {
		return err
	}
	d.snapshot = map[setKey]types.ResourceRecordSet{}
	for _, s := range sets {
		if _, ok := d.memberOf(s); ok || d.isAlias(s) {
			d.snapshot[setKeyOf(s)] = s
		}
	}
	return nil
}

// Route53's limits on one request: its records, counting an alias as one
// and an upsert's twice, and the characters of their values, an upsert's
// twice.
const (
	maxElements = 1000
	maxChars    = 32000
)

// plan is the changes that take the snapshot to its target: its records but
// gone relays', with put, and an alias for each group and type with records.
// They come as requests within Route53's limits: first the groups that lose
// their alias, then those that keep it, then those that gain one, each new
// alias after its group's first record, so the name never holds more aliases
// than the snapshot or the target does.
func (d *DNS) plan(gone map[fleet.RelayID]bool, put []types.ResourceRecordSet) ([][]types.Change, error) {
	target := map[setKey]types.ResourceRecordSet{}
	for k, s := range d.snapshot {
		if r, ok := d.memberOf(s); ok && !gone[r.relay] {
			target[k] = s
		}
	}
	for _, s := range put {
		target[setKeyOf(s)] = s
	}
	aliases := map[types.RRType]int{}
	for _, k := range sortedKeys(target) {
		g, ok := parseLabel(d.labelOf(target[k]))
		if !ok {
			continue
		}
		if a := d.alias(g, k.t); !hasKey(target, setKeyOf(a)) {
			target[setKeyOf(a)] = a
			aliases[k.t]++
		}
	}
	for _, t := range []types.RRType{types.RRTypeA, types.RRTypeAaaa} {
		if aliases[t] > geo.MaxAnchors {
			return nil, fmt.Errorf("route53: the update leaves %d %s aliases, more than Route53's %d", aliases[t], t, geo.MaxAnchors)
		}
	}

	type groupKey struct {
		label string
		t     types.RRType
	}
	type groupChanges struct {
		was, is   *types.ResourceRecordSet
		ups, dels []types.Change
	}
	groups := map[groupKey]*groupChanges{}
	all := maps.Clone(d.snapshot)
	maps.Copy(all, target)
	for _, k := range sortedKeys(all) {
		was, inWas := d.snapshot[k]
		is, inIs := target[k]
		gk := groupKey{d.labelOf(all[k]), k.t}
		g := groups[gk]
		if g == nil {
			g = &groupChanges{}
			groups[gk] = g
		}
		switch {
		case d.isAlias(all[k]):
			if inWas {
				g.was = &was
			}
			if inIs {
				g.is = &is
			}
		case !inIs:
			g.dels = append(g.dels, change(types.ChangeActionDelete, was))
		case !inWas || !same(was, is):
			g.ups = append(g.ups, change(types.ChangeActionUpsert, is))
		}
	}
	var losing, keeping, gaining []types.Change
	for _, gk := range slices.SortedFunc(maps.Keys(groups), func(a, b groupKey) int {
		return cmp.Or(cmp.Compare(a.label, b.label), cmp.Compare(a.t, b.t))
	}) {
		g := groups[gk]
		switch {
		case g.was != nil && g.is == nil:
			losing = append(losing, change(types.ChangeActionDelete, *g.was))
			losing = append(losing, g.dels...)
		case g.was == nil && g.is != nil:
			n := min(1, len(g.ups))
			gaining = append(gaining, g.ups[:n]...)
			gaining = append(gaining, change(types.ChangeActionUpsert, *g.is))
			gaining = append(gaining, g.ups[n:]...)
			gaining = append(gaining, g.dels...)
		default:
			keeping = append(keeping, g.ups...)
			keeping = append(keeping, g.dels...)
			if g.is != nil && !same(*g.was, *g.is) {
				keeping = append(keeping, change(types.ChangeActionUpsert, *g.is))
			}
		}
	}
	var reqs [][]types.Change
	var req []types.Change
	elements, chars := 0, 0
	for _, c := range slices.Concat(losing, keeping, gaining) {
		e, n := cost(c)
		if len(req) > 0 && (elements+e > maxElements || chars+n > maxChars) {
			reqs = append(reqs, d.ordered(req))
			req, elements, chars = nil, 0, 0
		}
		req = append(req, c)
		elements += e
		chars += n
	}
	if len(req) > 0 {
		reqs = append(reqs, d.ordered(req))
	}
	return reqs, nil
}

// ordered is a request's changes in the order that keeps the aliases fewest
// and every group's records there while its alias is: alias deletes, record
// upserts, record deletes, alias upserts.
func (d *DNS) ordered(cs []types.Change) []types.Change {
	rank := func(c types.Change) int {
		up := c.Action != types.ChangeActionDelete
		switch alias := d.isAlias(*c.ResourceRecordSet); {
		case alias && !up:
			return 0
		case up && !alias:
			return 1
		case !up:
			return 2
		}
		return 3
	}
	slices.SortStableFunc(cs, func(a, b types.Change) int { return cmp.Compare(rank(a), rank(b)) })
	return cs
}

// cost is a change's count toward Route53's limits.
func cost(c types.Change) (elements, chars int) {
	s := c.ResourceRecordSet
	elements = max(1, len(s.ResourceRecords))
	for _, r := range s.ResourceRecords {
		chars += len(aws.ToString(r.Value))
	}
	if c.Action == types.ChangeActionUpsert {
		elements, chars = 2*elements, 2*chars
	}
	return elements, chars
}

// send sends reqs in order, each into the snapshot once Route53 takes it.
func (d *DNS) send(ctx context.Context, reqs [][]types.Change) error {
	for _, cs := range reqs {
		if err := d.change(ctx, cs); err != nil {
			return err
		}
		for _, c := range cs {
			if k := setKeyOf(*c.ResourceRecordSet); c.Action == types.ChangeActionDelete {
				delete(d.snapshot, k)
			} else {
				d.snapshot[k] = *c.ResourceRecordSet
			}
		}
	}
	return nil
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
// Group is whether label is a group's, which no relay's name may be.
func Group(label string) bool {
	_, ok := parseLabel(label)
	return ok
}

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

func sameSet(a, b types.ResourceRecordSet) bool { return setKeyOf(a) == setKeyOf(b) }

// setKey is a record set's identity in its zone.
type setKey struct {
	name string
	t    types.RRType
	id   string
}

func setKeyOf(s types.ResourceRecordSet) setKey {
	return setKey{norm(aws.ToString(s.Name)), s.Type, aws.ToString(s.SetIdentifier)}
}

func sortedKeys(m map[setKey]types.ResourceRecordSet) []setKey {
	return slices.SortedFunc(maps.Keys(m), func(a, b setKey) int {
		return cmp.Or(cmp.Compare(a.name, b.name), cmp.Compare(a.t, b.t), cmp.Compare(a.id, b.id))
	})
}

func hasKey(m map[setKey]types.ResourceRecordSet, k setKey) bool {
	_, ok := m[k]
	return ok
}

// labelOf is the label of the group a record is in, or an alias points to.
func (d *DNS) labelOf(s types.ResourceRecordSet) string {
	if d.isAlias(s) {
		return aws.ToString(s.SetIdentifier)
	}
	return strings.TrimSuffix(norm(aws.ToString(s.Name)), "."+d.o.Name)
}

// same tells whether two versions of a record set say the same, however
// Route53 writes them.
func same(a, b types.ResourceRecordSet) bool {
	if !sameSet(a, b) || aws.ToInt64(a.TTL) != aws.ToInt64(b.TTL) || aws.ToBool(a.MultiValueAnswer) != aws.ToBool(b.MultiValueAnswer) ||
		!slices.Equal(values(a), values(b)) || (a.AliasTarget == nil) != (b.AliasTarget == nil) {
		return false
	}
	if a.AliasTarget != nil {
		zone := func(t *types.AliasTarget) string {
			return strings.TrimPrefix(aws.ToString(t.HostedZoneId), "/hostedzone/")
		}
		if norm(aws.ToString(a.AliasTarget.DNSName)) != norm(aws.ToString(b.AliasTarget.DNSName)) || zone(a.AliasTarget) != zone(b.AliasTarget) {
			return false
		}
	}
	return coordinates(a) == coordinates(b)
}

// values are a record set's values, addresses written one way, sorted.
func values(s types.ResourceRecordSet) []string {
	var vs []string
	for _, r := range s.ResourceRecords {
		v := aws.ToString(r.Value)
		if a, err := netip.ParseAddr(v); err == nil {
			v = a.String()
		}
		vs = append(vs, v)
	}
	slices.Sort(vs)
	return vs
}

// coordinates are a geoproximity record's, in hundredths of a degree.
func coordinates(s types.ResourceRecordSet) [3]int {
	if s.GeoProximityLocation == nil || s.GeoProximityLocation.Coordinates == nil {
		return [3]int{}
	}
	centi := func(p *string) int {
		v, _ := strconv.ParseFloat(aws.ToString(p), 64)
		return int(math.Round(v * 100))
	}
	c := s.GeoProximityLocation.Coordinates
	return [3]int{1, centi(c.Latitude), centi(c.Longitude)}
}

func change(a types.ChangeAction, s types.ResourceRecordSet) types.Change {
	return types.Change{Action: a, ResourceRecordSet: &s}
}

func norm(name string) string { return strings.ToLower(strings.TrimSuffix(name, ".")) }
