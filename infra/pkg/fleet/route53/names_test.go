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

// TestNamesOwnTheirLabels sets, changes and drops relays' names, touching
// no record outside its labels.
func TestNamesOwnTheirLabels(t *testing.T) {
	api := route53test.NewFake("Z1")
	others := []types.ResourceRecordSet{
		{Name: aws.String("edge.relay.example.com"), Type: types.RRTypeA, TTL: aws.Int64(60), ResourceRecords: []types.ResourceRecord{{Value: aws.String("192.0.2.9")}}},
		{Name: aws.String("f1.relay.example.com"), Type: types.RRTypeA, TTL: aws.Int64(60), ResourceRecords: []types.ResourceRecord{{Value: aws.String("192.0.2.8")}}},
		{Name: aws.String("x.f1-a.relay.example.com"), Type: types.RRTypeA, TTL: aws.Int64(60), ResourceRecords: []types.ResourceRecord{{Value: aws.String("192.0.2.7")}}},
		{Name: aws.String("f2-a.relay.example.com"), Type: types.RRTypeA, TTL: aws.Int64(60), ResourceRecords: []types.ResourceRecord{{Value: aws.String("192.0.2.6")}}},
		{Name: aws.String("x.f1.relay.example.com"), Type: types.RRTypeA, TTL: aws.Int64(60), ResourceRecords: []types.ResourceRecord{{Value: aws.String("192.0.2.5")}}},
		{Name: aws.String("f1a.relay.example.com"), Type: types.RRTypeA, TTL: aws.Int64(60), ResourceRecords: []types.ResourceRecord{{Value: aws.String("192.0.2.4")}}},
		{Name: aws.String("relay.example.com"), Type: types.RRTypeA, TTL: aws.Int64(60), ResourceRecords: []types.ResourceRecord{{Value: aws.String("192.0.2.3")}}},
	}
	api.Add(others...)
	n := route53.NewNames(api, route53.NamesOptions{ZoneID: "Z1", Zone: "relay.example.com.", Prefix: "f1-"})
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
		"f1-a": addrs("203.0.113.1", "203.0.113.2", "2001:db8::1"),
		"f1-b": addrs("2001:db8::2"),
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	want := map[string][]netip.Addr{"f1-a": addrs("203.0.113.1", "2001:db8::1"), "f1-b": addrs("2001:db8::2")}
	if got := read(); !maps.EqualFunc(got, want, slices.Equal) {
		t.Errorf("set: %v", got)
	}
	requests := api.Requests
	if err := n.Set(ctx, map[string][]netip.Addr{"f1-a": addrs("203.0.113.1", "2001:db8::1")}, nil); err != nil {
		t.Fatal(err)
	}
	if api.Requests != requests {
		t.Errorf("an unchanged name sent %d requests", api.Requests-requests)
	}
	// f1-a loses its IPv6 address; f1-b goes.
	if err := n.Set(ctx, map[string][]netip.Addr{"f1-a": addrs("203.0.113.3")}, []string{"f1-b", "f1-c"}); err != nil {
		t.Fatal(err)
	}
	want = map[string][]netip.Addr{"f1-a": addrs("203.0.113.3")}
	if got := read(); !maps.EqualFunc(got, want, slices.Equal) {
		t.Errorf("changed: %v", got)
	}
	if err := n.Set(ctx, nil, []string{"f1-a"}); err != nil {
		t.Fatal(err)
	}
	if len(api.Sets) != len(others) {
		t.Errorf("left %v", api.Sets)
	}
	if err := n.Set(ctx, map[string][]netip.Addr{"f2-a": addrs("203.0.113.4")}, nil); err == nil {
		t.Error("set a label outside the prefix")
	}
}
