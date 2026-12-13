// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package route53

import (
	"context"
	"fmt"
	"net/netip"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/route53"
	"github.com/aws/aws-sdk-go-v2/service/route53/types"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/cloud/cloudtest"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
)

// liveCassette is the live check's recording, which TestLiveCassette
// replays.
const liveCassette = "testdata/live.json"

// liveZone is the live check's own zone, never delegated: AWS reserves
// example.com.
const liveZone = "relay.strims-fleet-check.net"

// liveClients are well-known resolvers the live check asks as, and the
// relays (by number) each should get: Germany's are both of Frankfurt's.
var liveClients = []struct {
	where string
	ip    netip.Addr
	want  []int
}{
	{"Germany", netip.MustParseAddr("194.25.0.60"), []int{1, 2}},
	{"US", netip.MustParseAddr("4.2.2.2"), []int{3}},
	{"Australia", netip.MustParseAddr("139.130.4.5"), []int{4}},
}

func liveKept() []netip.Addr {
	var as []netip.Addr
	for _, c := range liveClients {
		as = append(as, c.ip)
	}
	return as
}

// liveCheck makes a zone of its own, routes relays 1 and 2 at Frankfurt and
// 3 at Newark, puts 4's records at Newark's anchor as an older anchor table
// would have, and moves them to Sydney's by routing 4; it asks Route53 what
// each of liveClients gets, unroutes Sydney's and then the rest, and deletes
// the zone. It waits pause between asks while Route53 syncs.
func liveCheck(t *testing.T, c *route53.Client, pause time.Duration) {
	ctx := t.Context()
	z, err := c.CreateHostedZone(ctx, &route53.CreateHostedZoneInput{
		Name: aws.String(liveZone), CallerReference: aws.String(fmt.Sprint("fleet-route53-check-", time.Now().UnixNano())),
		HostedZoneConfig: &types.HostedZoneConfig{Comment: aws.String("infra/pkg/fleet/route53 live check")},
	})
	if err != nil {
		t.Fatal(err)
	}
	zone := strings.TrimPrefix(aws.ToString(z.HostedZone.Id), "/hostedzone/")
	t.Cleanup(func() { dropZone(t, c, zone) })

	f := cloudtest.NewFake("live")
	f.Cat.Locations = append(f.Cat.Locations, cloud.Location{ID: "syd", Country: "AU", City: "Sydney", Lat: -33.87, Lng: 151.21, Zone: "au"})
	var ids []fleet.RelayID
	for i, loc := range []string{"fra", "fra", "ewr", "syd"} {
		n := f.AddUnmanaged(cloud.Node{
			Location: loc, State: cloud.StateRunning,
			IPv4: []netip.Addr{netip.MustParseAddr(v4(i + 1))}, IPv6: []netip.Addr{netip.MustParseAddr(v6(i + 1))},
		})
		ids = append(ids, fleet.RelayID{Account: "live", Node: n.ID})
	}
	d := New(c, &cloud.Providers{List: []cloud.Provider{f}}, Options{ZoneID: zone, Name: "edge." + liveZone})
	for _, id := range ids[:3] {
		if err := d.SetRouted(ctx, id, true); err != nil {
			t.Fatal(err)
		}
	}
	want := func(ns []int, addr func(int) string) func([]string) bool {
		var w []string
		for _, n := range ns {
			w = append(w, addr(n))
		}
		slices.Sort(w)
		return func(got []string) bool { return slices.Equal(got, w) }
	}
	ewr, syd := anchorGroup(40.74, -74.17), groupAt(-33.87, 151.21)
	if err := d.change(ctx, []types.Change{
		change(types.ChangeActionUpsert, d.member(ewr, syd, ids[3], types.RRTypeA, netip.MustParseAddr(v4(4)))),
		change(types.ChangeActionUpsert, d.member(ewr, syd, ids[3], types.RRTypeAaaa, netip.MustParseAddr(v6(4)))),
	}); err != nil {
		t.Fatal(err)
	}
	ask(t, c, zone, types.RRTypeA, liveClients[1].ip, pause, want([]int{3, 4}, v4))
	if got, astray, err := d.Routed(ctx); err != nil || !slices.Equal(got, ids[:3]) || !slices.Equal(astray, ids[3:]) {
		t.Fatalf("routed %v, astray %v, %v; want %v, %v", got, astray, err, ids[:3], ids[3:])
	}
	if err := d.SetRouted(ctx, ids[3], true); err != nil {
		t.Fatal(err)
	}
	for _, cl := range liveClients {
		ask(t, c, zone, types.RRTypeA, cl.ip, pause, want(cl.want, v4))
	}
	ask(t, c, zone, types.RRTypeAaaa, liveClients[0].ip, pause, want(liveClients[0].want, v6))
	if got, astray, err := d.Routed(ctx); err != nil || !slices.Equal(got, ids) || astray != nil {
		t.Fatalf("routed %v, astray %v, %v; want %v", got, astray, err, ids)
	}

	if err := d.SetRouted(ctx, ids[3], false); err != nil {
		t.Fatal(err)
	}
	ask(t, c, zone, types.RRTypeA, liveClients[2].ip, pause, func(got []string) bool {
		return len(got) > 0 && !slices.Contains(got, v4(4))
	})
	for _, id := range ids[:3] {
		if err := d.SetRouted(ctx, id, false); err != nil {
			t.Fatal(err)
		}
	}
	if got, astray, err := d.Routed(ctx); err != nil || got != nil || astray != nil {
		t.Fatalf("routed %v, astray %v, %v after unrouting all", got, astray, err)
	}
	if sets := zoneSets(t, c, zone); len(sets) != 2 {
		t.Errorf("%d sets left, want the zone's NS and SOA", len(sets))
	}
}

// ask asks Route53 for the name's t records as a client at ip until ok
// holds of the sorted answer.
func ask(t *testing.T, c *route53.Client, zone string, rt types.RRType, ip netip.Addr, pause time.Duration, ok func([]string) bool) {
	t.Helper()
	var got []string
	for range 40 {
		res, err := c.TestDNSAnswer(t.Context(), &route53.TestDNSAnswerInput{
			HostedZoneId: aws.String(zone), RecordName: aws.String("edge." + liveZone), RecordType: rt,
			ResolverIP: aws.String(ip.String()), EDNS0ClientSubnetIP: aws.String(ip.String()), EDNS0ClientSubnetMask: aws.String("24"),
		})
		if err != nil {
			t.Fatal(err)
		}
		// Route53 writes IPv6 addresses uncompressed.
		got = got[:0]
		for _, r := range res.RecordData {
			if a, err := netip.ParseAddr(r); err == nil {
				r = a.String()
			}
			got = append(got, r)
		}
		slices.Sort(got)
		if ok(got) {
			return
		}
		time.Sleep(pause)
	}
	t.Fatalf("%s as %s: %v", rt, ip, got)
}

func zoneSets(t *testing.T, c *route53.Client, zone string) []types.ResourceRecordSet {
	t.Helper()
	var sets []types.ResourceRecordSet
	in := &route53.ListResourceRecordSetsInput{HostedZoneId: aws.String(zone)}
	for {
		res, err := c.ListResourceRecordSets(context.Background(), in)
		if err != nil {
			t.Fatal(err)
		}
		sets = append(sets, res.ResourceRecordSets...)
		if !res.IsTruncated {
			return sets
		}
		in = &route53.ListResourceRecordSetsInput{
			HostedZoneId: aws.String(zone), StartRecordName: res.NextRecordName,
			StartRecordType: res.NextRecordType, StartRecordIdentifier: res.NextRecordIdentifier,
		}
	}
}

// dropZone deletes the zone's records but its NS and SOA, aliases first,
// then the zone.
func dropZone(t *testing.T, c *route53.Client, zone string) {
	var aliases, rest []types.Change
	for _, s := range zoneSets(t, c, zone) {
		switch {
		case s.Type == types.RRTypeNs || s.Type == types.RRTypeSoa:
		case s.AliasTarget != nil:
			aliases = append(aliases, change(types.ChangeActionDelete, s))
		default:
			rest = append(rest, change(types.ChangeActionDelete, s))
		}
	}
	if cs := append(aliases, rest...); len(cs) > 0 {
		if _, err := c.ChangeResourceRecordSets(context.Background(), &route53.ChangeResourceRecordSetsInput{
			HostedZoneId: aws.String(zone), ChangeBatch: &types.ChangeBatch{Changes: cs},
		}); err != nil {
			t.Errorf("zone %s left: %v", zone, err)
			return
		}
	}
	if _, err := c.DeleteHostedZone(context.Background(), &route53.DeleteHostedZoneInput{Id: aws.String(zone)}); err != nil {
		t.Errorf("zone %s left: %v", zone, err)
	}
}

// TestLiveCassette replays the live check's recording.
func TestLiveCassette(t *testing.T) {
	p := cloudtest.Replay(t, liveCassette)
	creds := aws.CredentialsProviderFunc(func(context.Context) (aws.Credentials, error) {
		return aws.Credentials{AccessKeyID: "replay", SecretAccessKey: "replay"}, nil
	})
	liveCheck(t, route53.New(route53.Options{Region: "us-east-1", Credentials: creds, HTTPClient: p.Client()}), 0)
}
