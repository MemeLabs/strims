// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package route53

import (
	"errors"
	"fmt"
	"net/netip"
	"slices"
	"testing"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/route53"
	"github.com/aws/aws-sdk-go-v2/service/route53/types"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
	"github.com/MemeLabs/strims/infra/pkg/fleet/route53/route53test"
)

const name = "edge.relay.example.com"

// Clients' places.
var (
	frankfurt = [2]float64{50.11, 8.68}
	newYork   = [2]float64{40.71, -74.01}
	sydney    = [2]float64{-33.87, 151.21}
)

// world is two fake accounts, both with a location at Frankfurt's
// coordinates, and a name over them.
type world struct {
	api  *route53test.Fake
	a, b *cloudtest.Fake
	dns  *DNS
	n    int
}

func newWorld(t *testing.T) *world {
	t.Helper()
	w := &world{api: route53test.NewFake("Z1"), a: cloudtest.NewFake("a"), b: cloudtest.NewFake("b")}
	w.a.Cat.Locations = append(w.a.Cat.Locations, cloud.Location{ID: "syd", Country: "AU", City: "Sydney", Lat: -33.87, Lng: 151.21, Zone: "au"})
	w.dns = New(w.api, &cloud.Providers{List: []cloud.Provider{w.a, w.b}}, Options{ZoneID: "Z1", Name: name})
	return w
}

// relay adds a node at location loc of account f, with an IPv4 address and,
// if v6, an IPv6 one.
func (w *world) relay(f *cloudtest.Fake, loc string, v6 bool) fleet.RelayID {
	w.n++
	n := cloud.Node{Location: loc, State: cloud.StateRunning, IPv4: []netip.Addr{netip.AddrFrom4([4]byte{203, 0, 113, byte(w.n)})}}
	if v6 {
		n.IPv6 = []netip.Addr{netip.AddrFrom16([16]byte{0x20, 0x01, 0x0d, 0xb8, 15: byte(w.n)})}
	}
	return fleet.RelayID{Account: f.Name(), Node: f.AddUnmanaged(n).ID}
}

func (w *world) set(t *testing.T, id fleet.RelayID, on bool) {
	t.Helper()
	if err := w.setErr(t, id, on); err != nil {
		t.Fatalf("SetRouted(%v, %v): %v", id, on, err)
	}
}

// setErr routes or unroutes id alone: its own failure, or the update's.
func (w *world) setErr(t *testing.T, id fleet.RelayID, on bool) error {
	failed, err := w.dns.SetRouted(t.Context(), map[fleet.RelayID]bool{id: on})
	if failed[id] != nil {
		return failed[id]
	}
	return err
}

func (w *world) answer(t types.RRType, at [2]float64) []string {
	return w.api.Answer(name, t, at[0], at[1])
}

func (w *world) routed(t *testing.T) (routed, astray []fleet.RelayID) {
	t.Helper()
	routed, astray, err := w.dns.Routed(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	return routed, astray
}

// plant puts relay id's A record, address n, in group g with g's alias, its
// location at point at: where an older anchor table would have put it. The
// name's DNS restarts, as a controller deployed with a newer table would.
func (w *world) plant(t *testing.T, id fleet.RelayID, g, at group, n int) {
	t.Helper()
	if err := w.dns.change(t.Context(), []types.Change{
		change(types.ChangeActionUpsert, w.dns.member(g, at, id, types.RRTypeA, netip.MustParseAddr(v4(n)))),
		change(types.ChangeActionUpsert, w.dns.alias(g, types.RRTypeA)),
	}); err != nil {
		t.Fatal(err)
	}
	w.restart()
}

// restart replaces the name's DNS with a new one, which lists the name
// afresh.
func (w *world) restart() { w.dns = New(w.api, w.dns.accounts, w.dns.o) }

func (w *world) aliasAt(g group) bool {
	return slices.ContainsFunc(w.api.Sets, func(s types.ResourceRecordSet) bool {
		return s.AliasTarget != nil && *s.SetIdentifier == g.label()
	})
}

var (
	newark = anchorGroup(40.74, -74.17)
	atSyd  = groupAt(-33.87, 151.21)
)

func v4(n int) string { return fmt.Sprintf("203.0.113.%d", n) }
func v6(n int) string { return fmt.Sprintf("2001:db8::%x", n) }

func TestNearestLocationAnswers(t *testing.T) {
	w := newWorld(t)
	f1, f2, e := w.relay(w.a, "fra", true), w.relay(w.a, "fra", true), w.relay(w.a, "ewr", true)
	for _, id := range []fleet.RelayID{f1, f2, e} {
		w.set(t, id, true)
	}
	if got, want := w.answer(types.RRTypeA, frankfurt), []string{v4(1), v4(2)}; !slices.Equal(got, want) {
		t.Errorf("Frankfurt A %v, want %v", got, want)
	}
	if got, want := w.answer(types.RRTypeAaaa, frankfurt), []string{v6(1), v6(2)}; !slices.Equal(got, want) {
		t.Errorf("Frankfurt AAAA %v, want %v", got, want)
	}
	if got, want := w.answer(types.RRTypeA, newYork), []string{v4(3)}; !slices.Equal(got, want) {
		t.Errorf("New York A %v, want %v", got, want)
	}
	if got, astray := w.routed(t); !slices.Equal(got, []fleet.RelayID{f1, f2, e}) || astray != nil {
		t.Errorf("routed %v, astray %v", got, astray)
	}
}

func TestNearbyLocationsShareAnAnchor(t *testing.T) {
	w := newWorld(t)
	w.a.Cat.Locations = append(w.a.Cat.Locations, cloud.Location{ID: "nue", Country: "DE", City: "Nuremberg", Lat: 49.45, Lng: 11.08, Zone: "eu"})
	w.set(t, w.relay(w.a, "fra", false), true)
	w.set(t, w.relay(w.a, "nue", false), true)
	if got, want := w.answer(types.RRTypeA, frankfurt), []string{v4(1), v4(2)}; !slices.Equal(got, want) {
		t.Errorf("Frankfurt %v, want %v", got, want)
	}
	if got, astray := w.routed(t); len(got) != 2 || astray != nil {
		t.Errorf("routed %v, astray %v", got, astray)
	}
	if len(w.api.Sets) != 3 {
		t.Errorf("%d sets, want two records and one alias", len(w.api.Sets))
	}
}

func TestEightOfNine(t *testing.T) {
	w := newWorld(t)
	for range 9 {
		w.set(t, w.relay(w.a, "fra", false), true)
	}
	if got := w.answer(types.RRTypeA, frankfurt); len(got) != 8 {
		t.Errorf("answer %v, want 8", got)
	}
	if got, _ := w.routed(t); len(got) != 9 {
		t.Errorf("routed %v, want 9", got)
	}
}

func TestUnroutingALocationsLastRelay(t *testing.T) {
	w := newWorld(t)
	f, e := w.relay(w.a, "fra", true), w.relay(w.a, "ewr", true)
	w.set(t, f, true)
	w.set(t, e, true)
	w.set(t, e, false)
	if got, want := w.answer(types.RRTypeA, newYork), []string{v4(1)}; !slices.Equal(got, want) {
		t.Errorf("New York after its relay left: %v, want %v", got, want)
	}
	for _, s := range w.api.Sets {
		if s.AliasTarget != nil && *s.SetIdentifier == newark.label() {
			t.Errorf("Newark's alias stayed: %v", *s.Name)
		}
	}
	w.set(t, f, false)
	if len(w.api.Sets) != 0 {
		t.Errorf("records left: %d", len(w.api.Sets))
	}
	if got := w.answer(types.RRTypeA, frankfurt); got != nil {
		t.Errorf("answer %v with nothing routed", got)
	}
}

func TestIdempotent(t *testing.T) {
	w := newWorld(t)
	f := w.relay(w.a, "fra", true)
	w.set(t, f, false)
	w.set(t, f, true)
	w.set(t, f, true)
	if len(w.api.Sets) != 4 {
		t.Errorf("%d sets after routing twice, want 4", len(w.api.Sets))
	}
	w.set(t, f, false)
	n := w.api.Changes
	w.set(t, f, false)
	if w.api.Changes != n {
		t.Errorf("unrouting an unrouted relay changed the zone")
	}
}

func TestUnroutingAGoneNode(t *testing.T) {
	w := newWorld(t)
	n, err := w.a.Create(t.Context(), cloud.NodeSpec{Name: "r", Location: "fra", Plan: "small"})
	if err != nil {
		t.Fatal(err)
	}
	id := fleet.RelayID{Account: "a", Node: n.ID}
	w.set(t, id, true)
	if err := w.a.Delete(t.Context(), n.ID); err != nil {
		t.Fatal(err)
	}
	if err := w.setErr(t, id, true); !errors.Is(err, cloud.ErrNotFound) {
		t.Errorf("routing a gone node: %v, want ErrNotFound", err)
	}
	w.set(t, id, false)
	if len(w.api.Sets) != 0 {
		t.Errorf("records left: %d", len(w.api.Sets))
	}
}

func TestAccountsShareCoordinates(t *testing.T) {
	w := newWorld(t)
	w.set(t, w.relay(w.a, "fra", false), true)
	w.set(t, w.relay(w.b, "fra", false), true)
	if got, want := w.answer(types.RRTypeA, frankfurt), []string{v4(1), v4(2)}; !slices.Equal(got, want) {
		t.Errorf("Frankfurt %v, want %v", got, want)
	}
	aliases := 0
	for _, s := range w.api.Sets {
		if s.AliasTarget != nil {
			aliases++
		}
	}
	if aliases != 1 {
		t.Errorf("%d aliases, want 1", aliases)
	}
}

func TestAAAAAliasFollowsAAAARecords(t *testing.T) {
	w := newWorld(t)
	only4, both := w.relay(w.a, "fra", false), w.relay(w.a, "fra", true)
	w.set(t, only4, true)
	if got := w.answer(types.RRTypeAaaa, frankfurt); got != nil {
		t.Errorf("AAAA %v from IPv4 relays", got)
	}
	w.set(t, both, true)
	if got, want := w.answer(types.RRTypeAaaa, frankfurt), []string{v6(2)}; !slices.Equal(got, want) {
		t.Errorf("AAAA %v, want %v", got, want)
	}
	w.set(t, both, false)
	if got := w.answer(types.RRTypeAaaa, frankfurt); got != nil {
		t.Errorf("AAAA %v after the IPv6 relay left", got)
	}
	if got, want := w.answer(types.RRTypeA, frankfurt), []string{v4(1)}; !slices.Equal(got, want) {
		t.Errorf("A %v, want %v", got, want)
	}
}

// TestRoutedTellsAstray tells records in a group with no alias, or in
// another anchor's group, astray.
func TestRoutedTellsAstray(t *testing.T) {
	w := newWorld(t)
	f, s := w.relay(w.a, "fra", false), w.relay(w.a, "syd", false)
	w.set(t, f, true)
	w.api.Sets = slices.DeleteFunc(w.api.Sets, func(s types.ResourceRecordSet) bool { return s.AliasTarget != nil })
	w.plant(t, s, newark, atSyd, 2)
	if got, astray := w.routed(t); got != nil || !slices.Equal(astray, []fleet.RelayID{f, s}) {
		t.Errorf("routed %v, astray %v", got, astray)
	}
	w.set(t, f, false)
	w.set(t, s, false)
	if len(w.api.Sets) != 0 {
		t.Errorf("records left: %d", len(w.api.Sets))
	}
	w.set(t, f, true)
	if got, astray := w.routed(t); !slices.Equal(got, []fleet.RelayID{f}) || astray != nil {
		t.Errorf("routed %v, astray %v after routing again", got, astray)
	}
}

// TestRouteMovesARelay moves a relay's records from where an older anchor
// table put them to its anchor's group.
func TestRouteMovesARelay(t *testing.T) {
	w := newWorld(t)
	e, s := w.relay(w.a, "ewr", false), w.relay(w.a, "syd", false)
	w.plant(t, s, newark, atSyd, 2)
	if got, astray := w.routed(t); got != nil || !slices.Equal(astray, []fleet.RelayID{s}) {
		t.Errorf("routed %v, astray %v", got, astray)
	}
	w.set(t, s, true)
	if w.aliasAt(newark) || len(w.api.Sets) != 2 {
		t.Errorf("%d sets, Newark's alias %v; want Sydney's record and alias", len(w.api.Sets), w.aliasAt(newark))
	}
	w.plant(t, s, newark, atSyd, 2)
	w.set(t, e, true)
	w.set(t, s, true)
	if got, want := w.answer(types.RRTypeA, newYork), []string{v4(1)}; !slices.Equal(got, want) {
		t.Errorf("New York %v, want %v", got, want)
	}
	if got, want := w.answer(types.RRTypeA, sydney), []string{v4(2)}; !slices.Equal(got, want) {
		t.Errorf("Sydney %v, want %v", got, want)
	}
	if got, astray := w.routed(t); !slices.Equal(got, []fleet.RelayID{e, s}) || astray != nil {
		t.Errorf("routed %v, astray %v", got, astray)
	}
}

func TestOneListing(t *testing.T) {
	w := newWorld(t)
	f, e := w.relay(w.a, "fra", true), w.relay(w.a, "ewr", true)
	w.set(t, f, true)
	w.set(t, e, true)
	w.set(t, f, false)
	w.routed(t)
	if w.api.Lists != 1 {
		t.Errorf("%d listings, want 1", w.api.Lists)
	}
}

// TestStaleSnapshotRefreshes sends an update the snapshot made stale, which
// Route53 rejects, and sends it again rebuilt from a fresh listing.
func TestStaleSnapshotRefreshes(t *testing.T) {
	w := newWorld(t)
	f := w.relay(w.a, "fra", true)
	w.set(t, f, true)
	w.api.Sets = slices.DeleteFunc(w.api.Sets, func(s types.ResourceRecordSet) bool {
		return s.AliasTarget == nil && s.Type == types.RRTypeA
	})
	n := w.api.Changes
	w.set(t, f, false)
	if w.api.Lists != 2 || w.api.Changes != n+1 || len(w.api.Sets) != 0 {
		t.Errorf("%d listings, %d changes, %d sets; want 2, 1 and none", w.api.Lists, w.api.Changes-n, len(w.api.Sets))
	}
}

// TestFailingTwiceReturns returns an update's second failure, after which
// the next update lists first.
func TestFailingTwiceReturns(t *testing.T) {
	w := newWorld(t)
	f, e := w.relay(w.a, "fra", false), w.relay(w.a, "ewr", false)
	w.set(t, f, true)
	w.api.FailNext = 2
	if err := w.setErr(t, e, true); !errors.Is(err, route53test.ErrFailed) {
		t.Fatalf("SetRouted: %v, want the fake's failure", err)
	}
	if w.api.Lists != 2 {
		t.Errorf("%d listings after failing twice, want 2", w.api.Lists)
	}
	w.set(t, e, true)
	if w.api.Lists != 3 {
		t.Errorf("%d listings, want 3: the update after a failed one lists", w.api.Lists)
	}
	if got, astray := w.routed(t); !slices.Equal(got, []fleet.RelayID{f, e}) || astray != nil {
		t.Errorf("routed %v, astray %v", got, astray)
	}
}

// atSea is the i'th of a row of groups in the South Atlantic, where no anchor
// is.
func atSea(i int) group { return group{lat: -4000 - i, lng: -2000} }

// TestAnchorQuota refuses an update that would leave more aliases than
// Route53 keeps, and takes one that frees an alias as it adds one.
func TestAnchorQuota(t *testing.T) {
	w := newWorld(t)
	var planted []fleet.RelayID
	for i := range route53test.MaxGeoproximity {
		id := w.relay(w.b, "fra", false)
		w.plant(t, id, atSea(i), atSea(i), i+1)
		planted = append(planted, id)
	}
	f := w.relay(w.a, "fra", false)
	n, sent := w.api.Changes, w.api.Requests
	if err := w.setErr(t, f, true); err == nil || w.api.Requests != sent {
		t.Fatalf("routing a 31st anchor: %v after %d requests, want an error before any", err, w.api.Requests-sent)
	}
	if failed, err := w.dns.SetRouted(t.Context(), map[fleet.RelayID]bool{planted[0]: false, f: true}); err != nil || failed != nil {
		t.Fatalf("SetRouted: %v, %v", failed, err)
	}
	if w.api.Changes != n+1 || w.aliasAt(atSea(0)) || !w.aliasAt(anchorGroup(50.11, 8.68)) {
		t.Errorf("%d changes, sea alias %v, Frankfurt's %v; want 1, false, true", w.api.Changes-n, w.aliasAt(atSea(0)), w.aliasAt(anchorGroup(50.11, 8.68)))
	}
}

// TestLargeMoveSplits moves 400 relays off 20 planted groups onto 20 anchors:
// more than one request holds, and more aliases than Route53 keeps if the new
// ones came first.
func TestLargeMoveSplits(t *testing.T) {
	w := newWorld(t)
	var anchors []group
	for lat := -50.0; lat <= 70 && len(anchors) < 20; lat += 5 {
		for lng := -180.0; lng < 180 && len(anchors) < 20; lng += 5 {
			if g := anchorGroup(lat, lng); !slices.Contains(anchors, g) {
				anchors = append(anchors, g)
			}
		}
	}
	routed := map[fleet.RelayID]bool{}
	for i, g := range anchors {
		lat, lng := g.degrees()
		loc := fmt.Sprint("x", i)
		w.a.Cat.Locations = append(w.a.Cat.Locations, cloud.Location{ID: loc, Country: "XX", City: loc, Lat: lat, Lng: lng, Zone: "x"})
		var cs []types.Change
		for j := range 20 {
			ip := netip.AddrFrom4([4]byte{10, 0, byte(i), byte(j)})
			id := fleet.RelayID{Account: "a", Node: w.a.AddUnmanaged(cloud.Node{Location: loc, State: cloud.StateRunning, IPv4: []netip.Addr{ip}}).ID}
			cs = append(cs, change(types.ChangeActionUpsert, w.dns.member(atSea(i), atSea(i), id, types.RRTypeA, ip)))
			routed[id] = true
		}
		cs = append(cs, change(types.ChangeActionUpsert, w.dns.alias(atSea(i), types.RRTypeA)))
		if err := w.dns.change(t.Context(), cs); err != nil {
			t.Fatal(err)
		}
	}
	w.restart()
	n := w.api.Changes
	if failed, err := w.dns.SetRouted(t.Context(), routed); err != nil || failed != nil {
		t.Fatalf("SetRouted: %v, %v", failed, err)
	}
	if w.api.Changes != n+2 {
		t.Errorf("%d requests, want 2", w.api.Changes-n)
	}
	if got, astray := w.routed(t); len(got) != 400 || astray != nil {
		t.Errorf("%d routed, astray %v", len(got), astray)
	}
	for i, g := range anchors {
		if w.aliasAt(atSea(i)) || !w.aliasAt(g) {
			t.Errorf("group %d: sea alias %v, anchor's %v", i, w.aliasAt(atSea(i)), w.aliasAt(g))
		}
	}
}

// TestOrphanAliasGoes deletes an alias whose group has no records.
func TestOrphanAliasGoes(t *testing.T) {
	w := newWorld(t)
	w.api.Add(w.dns.alias(atSea(0), types.RRTypeA))
	w.set(t, w.relay(w.a, "fra", false), true)
	if w.aliasAt(atSea(0)) || len(w.api.Sets) != 2 {
		t.Errorf("%d sets, orphan %v; want Frankfurt's record and alias", len(w.api.Sets), w.aliasAt(atSea(0)))
	}
}

func TestListStopsAtTheName(t *testing.T) {
	w := newWorld(t)
	other := func(n string) types.ResourceRecordSet {
		return types.ResourceRecordSet{Name: aws.String(n), Type: types.RRTypeA, TTL: aws.Int64(60), ResourceRecords: []types.ResourceRecord{{Value: aws.String("203.0.113.200")}}}
	}
	w.api.Add(other("hz-fsn-1.relay.example.com"), other("zz.relay.example.com"), other("edge-x.relay.example.com"))
	f := w.relay(w.a, "fra", true)
	w.set(t, f, true)
	w.set(t, w.relay(w.a, "syd", true), true)
	if got, _ := w.routed(t); len(got) != 2 {
		t.Errorf("routed %v", got)
	}
	w.set(t, f, false)
	if len(w.api.Sets) != 3+4 {
		t.Errorf("%d sets, want the other names' 3 and Sydney's 4", len(w.api.Sets))
	}
}

func TestFakeRefuses(t *testing.T) {
	api := route53test.NewFake("Z1")
	geoAt := func(id, lat, lng string) types.Change {
		return change(types.ChangeActionCreate, types.ResourceRecordSet{
			Name: aws.String(name), Type: types.RRTypeA, SetIdentifier: aws.String(id), TTL: aws.Int64(60),
			ResourceRecords:      []types.ResourceRecord{{Value: aws.String("203.0.113.1")}},
			GeoProximityLocation: &types.GeoProximityLocation{Coordinates: &types.Coordinates{Latitude: aws.String(lat), Longitude: aws.String(lng)}},
		})
	}
	for _, c := range []struct {
		what string
		cs   []types.Change
	}{
		{"two at one location", []types.Change{geoAt("x", "50.11", "8.68"), geoAt("y", "50.11", "8.68")}},
		{"three decimals", []types.Change{geoAt("x", "50.111", "8.68")}},
		{"an alias to nothing", []types.Change{change(types.ChangeActionCreate, (&DNS{o: Options{ZoneID: "Z1", Name: name}}).alias(groupAt(1, 1), types.RRTypeA))}},
		{"an atomic batch", []types.Change{geoAt("x", "50.11", "8.68"), change(types.ChangeActionDelete, types.ResourceRecordSet{Name: aws.String("no." + name), Type: types.RRTypeA})}},
		{"31 at a name", func() (cs []types.Change) {
			for i := range route53test.MaxGeoproximity + 1 {
				cs = append(cs, geoAt(fmt.Sprint(i), centi(-4000-i), "-20.00"))
			}
			return cs
		}()},
		{"1,001 elements", func() (cs []types.Change) {
			for i := range 501 {
				cs = append(cs, change(types.ChangeActionUpsert, types.ResourceRecordSet{
					Name: aws.String(name), Type: types.RRTypeA, SetIdentifier: aws.String(fmt.Sprint(i)), TTL: aws.Int64(60),
					MultiValueAnswer: aws.Bool(true), ResourceRecords: []types.ResourceRecord{{Value: aws.String(v4(i % 250))}},
				}))
			}
			return cs
		}()},
	} {
		_, err := api.ChangeResourceRecordSets(t.Context(), &route53.ChangeResourceRecordSetsInput{HostedZoneId: aws.String("Z1"), ChangeBatch: &types.ChangeBatch{Changes: c.cs}})
		var ib *types.InvalidChangeBatch
		if !errors.As(err, &ib) {
			t.Errorf("%s: %v, want InvalidChangeBatch", c.what, err)
		}
		if len(api.Sets) != 0 {
			t.Errorf("%s: %d sets kept", c.what, len(api.Sets))
		}
	}
}

func TestGroupLabels(t *testing.T) {
	for _, c := range []struct {
		lat, lng      float64
		label, la, lo string
	}{
		{50.11, 8.68, "n5011-e868", "50.11", "8.68"},
		{-33.87, 151.21, "s3387-e15121", "-33.87", "151.21"},
		{40.7449, -74.1717, "n4074-w7417", "40.74", "-74.17"},
		{0.004, -0.05, "n0-w5", "0.00", "-0.05"},
	} {
		g := groupAt(c.lat, c.lng)
		if g.label() != c.label || centi(g.lat) != c.la || centi(g.lng) != c.lo {
			t.Errorf("%v,%v: %s %s %s, want %s %s %s", c.lat, c.lng, g.label(), centi(g.lat), centi(g.lng), c.label, c.la, c.lo)
		}
		if p, ok := parseLabel(c.label); !ok || p != g || !Group(c.label) {
			t.Errorf("parseLabel(%s) = %v, %v; want %v", c.label, p, ok, g)
		}
	}
	for _, bad := range []string{"", "n5011", "x5011-e868", "n5011-q868", "n-e868", "n5011-e", "n-5011-e868", "n50.11-e868", "static-europe"} {
		if g, ok := parseLabel(bad); ok || Group(bad) {
			t.Errorf("parseLabel(%q) = %v", bad, g)
		}
	}
}

// TestApexBesideNames routes relays at a zone's apex while Names names them
// in the same zone: neither reads or changes the other's records.
func TestApexBesideNames(t *testing.T) {
	const zone = "relay.example.com"
	w := newWorld(t)
	w.dns = New(w.api, w.dns.accounts, Options{ZoneID: "Z1", Name: zone})
	names := NewNames(w.api, NamesOptions{ZoneID: "Z1", Zone: zone})
	w.api.Add(types.ResourceRecordSet{Name: aws.String(zone), Type: types.RRTypeNs, TTL: aws.Int64(300), ResourceRecords: []types.ResourceRecord{{Value: aws.String("ns-1.example.net.")}}})
	fra, syd := w.relay(w.a, "fra", true), w.relay(w.a, "syd", false)
	ctx := t.Context()
	label := func(n int) map[string][]netip.Addr {
		return map[string][]netip.Addr{fmt.Sprintf("r%d", n): {netip.MustParseAddr(v4(n))}}
	}
	if err := names.Set(ctx, label(1), nil); err != nil {
		t.Fatal(err)
	}
	w.set(t, fra, true)
	if err := names.Set(ctx, label(2), nil); err != nil {
		t.Fatal(err)
	}
	w.set(t, syd, true)
	if routed, astray := w.routed(t); len(routed) != 2 || len(astray) != 0 {
		t.Errorf("routed %v, astray %v", routed, astray)
	}
	if got := w.api.Answer(zone, types.RRTypeA, frankfurt[0], frankfurt[1]); !slices.Equal(got, []string{v4(1)}) {
		t.Errorf("Frankfurt is answered %v", got)
	}
	if got, err := names.Read(ctx); err != nil || len(got) != 2 {
		t.Errorf("names %v, %v", got, err)
	}
	w.set(t, fra, false)
	if err := names.Set(ctx, nil, []string{"r2"}); err != nil {
		t.Fatal(err)
	}
	if routed, _ := w.routed(t); !slices.Equal(routed, []fleet.RelayID{syd}) {
		t.Errorf("routed %v", routed)
	}
	if got, err := names.Read(ctx); err != nil || len(got) != 1 || len(got["r1"]) != 1 {
		t.Errorf("names %v, %v", got, err)
	}
	w.restart()
	if routed, _ := w.routed(t); !slices.Equal(routed, []fleet.RelayID{syd}) {
		t.Errorf("relisted, routed %v", routed)
	}
}
