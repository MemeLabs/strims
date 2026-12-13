// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package route53_test

import (
	"context"
	"maps"
	"net/netip"
	"slices"
	"testing"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/route53/types"

	"github.com/MemeLabs/strims/infra/pkg/fleet/route53"
	"github.com/MemeLabs/strims/infra/pkg/fleet/route53/route53test"
)

func addrs(ss ...string) []netip.Addr {
	var out []netip.Addr
	for _, s := range ss {
		out = append(out, netip.MustParseAddr(s))
	}
	return out
}

func values(vs ...string) []types.ResourceRecord {
	var out []types.ResourceRecord
	for _, v := range vs {
		out = append(out, types.ResourceRecord{Value: aws.String(v)})
	}
	return out
}

// TestNamesOwnTheirLabels sets, changes and drops relays' names, touching
// none of the zone's other records: the apex's own, the routing records at
// and beside it, and anything deeper.
func TestNamesOwnTheirLabels(t *testing.T) {
	api := route53test.NewFake("Z1")
	group := "n5000-e1000.relay.example.com"
	others := []types.ResourceRecordSet{
		{Name: aws.String("relay.example.com"), Type: types.RRTypeNs, TTL: aws.Int64(300), ResourceRecords: values("ns-1.example.net.")},
		{Name: aws.String("_acme-challenge.relay.example.com"), Type: types.RRTypeTxt, TTL: aws.Int64(60), ResourceRecords: values(`"token"`)},
		{Name: aws.String(group), Type: types.RRTypeA, SetIdentifier: aws.String("a/1/n5011-e868"), MultiValueAnswer: aws.Bool(true), TTL: aws.Int64(60), ResourceRecords: values("192.0.2.9")},
		{
			Name: aws.String("relay.example.com"), Type: types.RRTypeA, SetIdentifier: aws.String("n5000-e1000"),
			GeoProximityLocation: &types.GeoProximityLocation{Coordinates: &types.Coordinates{Latitude: aws.String("50.00"), Longitude: aws.String("10.00")}},
			AliasTarget:          &types.AliasTarget{DNSName: aws.String(group), HostedZoneId: aws.String("Z1")},
		},
		{Name: aws.String("x.a.relay.example.com"), Type: types.RRTypeA, TTL: aws.Int64(60), ResourceRecords: values("192.0.2.7")},
	}
	api.Add(others...)
	n := route53.NewNames(api, route53.NamesOptions{ZoneID: "Z1", Zone: "relay.example.com."})
	ctx := context.Background()
	read := func() map[string][]netip.Addr {
		t.Helper()
		got, err := n.Read(ctx)
		if err != nil {
			t.Fatal(err)
		}
		return got
	}
	if got := read(); len(got) != 0 {
		t.Errorf("empty: %v", got)
	}
	err := n.Set(ctx, map[string][]netip.Addr{
		"a": addrs("203.0.113.1", "203.0.113.2", "2001:db8::1"),
		"b": addrs("2001:db8::2"),
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	want := map[string][]netip.Addr{"a": addrs("203.0.113.1", "2001:db8::1"), "b": addrs("2001:db8::2")}
	if got := read(); !maps.EqualFunc(got, want, slices.Equal) {
		t.Errorf("set: %v", got)
	}
	requests := api.Requests
	if err := n.Set(ctx, map[string][]netip.Addr{"a": addrs("203.0.113.1", "2001:db8::1")}, nil); err != nil {
		t.Fatal(err)
	}
	if api.Requests != requests {
		t.Errorf("an unchanged name sent %d requests", api.Requests-requests)
	}
	// a loses its IPv6 address; b goes.
	if err := n.Set(ctx, map[string][]netip.Addr{"a": addrs("203.0.113.3")}, []string{"b", "c"}); err != nil {
		t.Fatal(err)
	}
	want = map[string][]netip.Addr{"a": addrs("203.0.113.3")}
	if got := read(); !maps.EqualFunc(got, want, slices.Equal) {
		t.Errorf("changed: %v", got)
	}
	if err := n.Set(ctx, nil, []string{"a"}); err != nil {
		t.Fatal(err)
	}
	if len(api.Sets) != len(others) {
		t.Errorf("left %v", api.Sets)
	}
	for _, label := range []string{"n5000-e1000", "s1-w2", "x.a", ""} {
		if err := n.Set(ctx, map[string][]netip.Addr{label: addrs("203.0.113.4")}, nil); err == nil {
			t.Errorf("set %q", label)
		}
	}
}
