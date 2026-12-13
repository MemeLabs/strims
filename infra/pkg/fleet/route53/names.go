// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package route53

import (
	"context"
	"fmt"
	"maps"
	"net/netip"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/route53"
	"github.com/aws/aws-sdk-go-v2/service/route53/types"
)

// Names are the relays' own names, one label under the zone: an A and an
// AAAA record for each, at the first address of each family. Names owns
// every simple A and AAAA record whose label starts with its prefix.
type Names struct {
	api API
	o   NamesOptions
	mu  sync.Mutex
}

// NamesOptions say where the names are.
type NamesOptions struct {
	// ZoneID is the hosted zone and Zone its name.
	ZoneID, Zone string
	// Prefix begins every label Names owns.
	Prefix string
	// TTL is the records'; 0 is five minutes.
	TTL time.Duration
}

// NewNames is the names o describes.
func NewNames(api API, o NamesOptions) *Names {
	o.Zone = norm(o.Zone)
	o.Prefix = strings.ToLower(o.Prefix)
	if o.TTL <= 0 {
		o.TTL = 5 * time.Minute
	}
	return &Names{api: api, o: o}
}

// Name is label's name.
func (n *Names) Name(label string) string { return strings.ToLower(label) + "." + n.o.Zone }

// Read is each label's addresses.
func (n *Names) Read(ctx context.Context) (map[string][]netip.Addr, error) {
	n.mu.Lock()
	defer n.mu.Unlock()
	sets, err := n.list(ctx)
	if err != nil {
		return nil, err
	}
	out := map[string][]netip.Addr{}
	for _, s := range sets {
		label := n.labelOf(s)
		for _, r := range s.ResourceRecords {
			if a, err := netip.ParseAddr(aws.ToString(r.Value)); err == nil {
				out[label] = append(out[label], a)
			}
		}
	}
	for _, as := range out {
		slices.SortFunc(as, func(a, b netip.Addr) int { return a.Compare(b) })
	}
	return out, nil
}

// Set gives each label in put the records of its addresses, the first of
// each family, and deletes the records of each label in drop.
func (n *Names) Set(ctx context.Context, put map[string][]netip.Addr, drop []string) error {
	n.mu.Lock()
	defer n.mu.Unlock()
	sets, err := n.list(ctx)
	if err != nil {
		return err
	}
	have := map[setKey]types.ResourceRecordSet{}
	for _, s := range sets {
		have[setKeyOf(s)] = s
	}
	var cs []types.Change
	want := map[setKey]bool{}
	for _, label := range slices.Sorted(maps.Keys(put)) {
		if !strings.HasPrefix(strings.ToLower(label), n.o.Prefix) {
			return fmt.Errorf("route53: %s isn't a name of %s*", label, n.o.Prefix)
		}
		for _, a := range Firsts(put[label]) {
			t := types.RRTypeAaaa
			if a.Is4() {
				t = types.RRTypeA
			}
			s := types.ResourceRecordSet{
				Name: aws.String(n.Name(label)), Type: t, TTL: aws.Int64(int64(n.o.TTL / time.Second)),
				ResourceRecords: []types.ResourceRecord{{Value: aws.String(a.String())}},
			}
			want[setKeyOf(s)] = true
			if old, ok := have[setKeyOf(s)]; !ok || !same(old, s) {
				cs = append(cs, change(types.ChangeActionUpsert, s))
			}
		}
	}
	gone := map[string]bool{}
	for _, label := range drop {
		gone[strings.ToLower(label)] = true
	}
	for _, s := range sets {
		label := n.labelOf(s)
		if _, kept := put[label]; (kept && !want[setKeyOf(s)]) || gone[label] {
			cs = append(cs, change(types.ChangeActionDelete, s))
		}
	}
	for len(cs) > 0 {
		k, elements, chars := 0, 0, 0
		for ; k < len(cs); k++ {
			e, c := cost(cs[k])
			if k > 0 && (elements+e > maxElements || chars+c > maxChars) {
				break
			}
			elements, chars = elements+e, chars+c
		}
		if _, err := n.api.ChangeResourceRecordSets(ctx, &route53.ChangeResourceRecordSetsInput{
			HostedZoneId: aws.String(n.o.ZoneID),
			ChangeBatch:  &types.ChangeBatch{Changes: cs[:k]},
		}); err != nil {
			return fmt.Errorf("route53: change: %w", err)
		}
		cs = cs[k:]
	}
	return nil
}

// Firsts are the addresses a name of ips has: the first of each family, in
// order.
func Firsts(ips []netip.Addr) []netip.Addr {
	var out []netip.Addr
	for _, v4 := range []bool{true, false} {
		if i := slices.IndexFunc(ips, func(a netip.Addr) bool { return a.Unmap().Is4() == v4 }); i >= 0 {
			out = append(out, ips[i].Unmap())
		}
	}
	slices.SortFunc(out, func(a, b netip.Addr) int { return a.Compare(b) })
	return out
}

// labelOf is the label of one of the names' record sets.
func (n *Names) labelOf(s types.ResourceRecordSet) string {
	return strings.TrimSuffix(norm(aws.ToString(s.Name)), "."+n.o.Zone)
}

// list is the names' record sets.
func (n *Names) list(ctx context.Context) ([]types.ResourceRecordSet, error) {
	start := n.o.Zone
	if p := strings.TrimRight(n.o.Prefix, "-"); p != "" {
		start = p + "." + start
	}
	in := &route53.ListResourceRecordSetsInput{HostedZoneId: aws.String(n.o.ZoneID), StartRecordName: aws.String(start)}
	var sets []types.ResourceRecordSet
	for {
		res, err := n.api.ListResourceRecordSets(ctx, in)
		if err != nil {
			return nil, fmt.Errorf("route53: list: %w", err)
		}
		// Route53 lists names with their labels reversed, so the labels
		// beginning with the prefix, and the names under them, are
		// contiguous, after the name start and any under it.
		for _, s := range res.ResourceRecordSets {
			rest, ok := strings.CutSuffix(norm(aws.ToString(s.Name)), "."+n.o.Zone)
			top := rest[strings.LastIndex(rest, ".")+1:]
			switch {
			case !ok || !strings.HasPrefix(top, n.o.Prefix) && top < n.o.Prefix:
				continue
			case !strings.HasPrefix(top, n.o.Prefix):
				return sets, nil
			case rest == top && s.SetIdentifier == nil && s.AliasTarget == nil && (s.Type == types.RRTypeA || s.Type == types.RRTypeAaaa):
				sets = append(sets, s)
			}
		}
		if !res.IsTruncated {
			return sets, nil
		}
		in = &route53.ListResourceRecordSetsInput{
			HostedZoneId: aws.String(n.o.ZoneID), StartRecordName: res.NextRecordName,
			StartRecordType: res.NextRecordType, StartRecordIdentifier: res.NextRecordIdentifier,
		}
	}
}
