// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package route53

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"net/netip"
	"reflect"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/route53"
	"github.com/aws/aws-sdk-go-v2/service/route53/types"

	"github.com/MemeLabs/strims/infra/pkg/fleet/geo"
)

// fakeAPI is a hosted zone that holds Route53's documented rules for the
// records DNS writes, and answers queries as Route53 routes them.
type fakeAPI struct {
	zone string
	// page is the most sets a list returns.
	page int
	sets []types.ResourceRecordSet
	// changes are the changes it took; requests, those it was sent.
	changes, requests int
	lists             int
	// failNext is how many changes fail next, whatever they are.
	failNext int
}

// maxGeoproximity is the most geoproximity records Route53 keeps of a name
// and type.
const maxGeoproximity = 30

var errFailed = errors.New("fake: the change failed")

func newFakeAPI(zone string) *fakeAPI { return &fakeAPI{zone: zone, page: 3} }

func invalid(format string, a ...any) error {
	return &types.InvalidChangeBatch{Messages: []string{fmt.Sprintf(format, a...)}}
}

func (f *fakeAPI) ChangeResourceRecordSets(_ context.Context, in *route53.ChangeResourceRecordSetsInput, _ ...func(*route53.Options)) (*route53.ChangeResourceRecordSetsOutput, error) {
	if aws.ToString(in.HostedZoneId) != f.zone {
		return nil, &types.NoSuchHostedZone{}
	}
	f.requests++
	if f.failNext > 0 {
		f.failNext--
		return nil, errFailed
	}
	elements, chars := 0, 0
	for _, c := range in.ChangeBatch.Changes {
		e, n := len(c.ResourceRecordSet.ResourceRecords), 0
		if c.ResourceRecordSet.AliasTarget != nil {
			e = 1
		}
		for _, r := range c.ResourceRecordSet.ResourceRecords {
			n += len(aws.ToString(r.Value))
		}
		if c.Action == types.ChangeActionUpsert {
			e, n = 2*e, 2*n
		}
		elements, chars = elements+e, chars+n
	}
	if elements > 1000 || chars > 32000 {
		return nil, invalid("%d elements and %d characters, more than 1,000 or 32,000", elements, chars)
	}
	sets := slices.Clone(f.sets)
	for _, c := range in.ChangeBatch.Changes {
		s := canon(*c.ResourceRecordSet)
		i := slices.IndexFunc(sets, func(o types.ResourceRecordSet) bool { return sameSet(o, s) })
		switch c.Action {
		case types.ChangeActionCreate:
			if i >= 0 {
				return nil, invalid("%s %s %s exists", aws.ToString(s.Name), s.Type, aws.ToString(s.SetIdentifier))
			}
			sets = append(sets, s)
		case types.ChangeActionUpsert:
			if i >= 0 {
				sets[i] = s
			} else {
				sets = append(sets, s)
			}
		case types.ChangeActionDelete:
			if i < 0 || !reflect.DeepEqual(sets[i], s) {
				return nil, invalid("no %s %s %s as given", aws.ToString(s.Name), s.Type, aws.ToString(s.SetIdentifier))
			}
			sets = slices.Delete(sets, i, i+1)
		}
	}
	if err := f.valid(sets); err != nil {
		return nil, err
	}
	f.sets = sets
	f.changes++
	return &route53.ChangeResourceRecordSetsOutput{ChangeInfo: &types.ChangeInfo{
		Id: aws.String(fmt.Sprint("/change/C", f.changes)), Status: types.ChangeStatusPending,
	}}, nil
}

type policy int

const (
	simple policy = iota
	multivalue
	geoproximity
	other
)

func policyOf(s types.ResourceRecordSet) policy {
	switch {
	case s.SetIdentifier == nil:
		return simple
	case aws.ToBool(s.MultiValueAnswer):
		return multivalue
	case s.GeoProximityLocation != nil:
		return geoproximity
	}
	return other
}

var (
	latPattern = regexp.MustCompile(`^[-+]?[0-9]{1,2}(\.[0-9]{0,2})?$`)
	lngPattern = regexp.MustCompile(`^[-+]?[0-9]{1,3}(\.[0-9]{0,2})?$`)
)

// valid holds the zone's sets to Route53's rules.
func (f *fakeAPI) valid(sets []types.ResourceRecordSet) error {
	byKey := map[key][]types.ResourceRecordSet{}
	for _, s := range sets {
		byKey[keyOf(s)] = append(byKey[keyOf(s)], s)
	}
	for k, ss := range byKey {
		p := policyOf(ss[0])
		if p == simple && len(ss) > 1 {
			return invalid("%s %s: two sets without identifiers", k.name, k.t)
		}
		if p == geoproximity && len(ss) > maxGeoproximity {
			return invalid("%s %s: %d geoproximity records, more than %d", k.name, k.t, len(ss), maxGeoproximity)
		}
		where := map[[2]string]bool{}
		for _, s := range ss {
			if policyOf(s) != p {
				return invalid("%s %s: routing policies mixed", k.name, k.t)
			}
			if s.AliasTarget != nil {
				if p == multivalue {
					return invalid("%s %s: a multivalue answer record can't be an alias", k.name, k.t)
				}
				if s.TTL != nil || len(s.ResourceRecords) > 0 {
					return invalid("%s %s: an alias has no TTL or values", k.name, k.t)
				}
				if aws.ToString(s.AliasTarget.HostedZoneId) != f.zone || len(byKey[key{norm(*s.AliasTarget.DNSName), s.Type}]) == 0 {
					return invalid("%s %s: alias target %s has no %s records", k.name, k.t, *s.AliasTarget.DNSName, s.Type)
				}
			} else {
				if s.TTL == nil || len(s.ResourceRecords) == 0 {
					return invalid("%s %s: no TTL or values", k.name, k.t)
				}
				for _, r := range s.ResourceRecords {
					a, err := netip.ParseAddr(aws.ToString(r.Value))
					if err != nil || a.Is4() != (s.Type == types.RRTypeA) {
						return invalid("%s %s: value %q", k.name, k.t, aws.ToString(r.Value))
					}
				}
			}
			if p == geoproximity {
				c := s.GeoProximityLocation.Coordinates
				if c == nil || !latPattern.MatchString(aws.ToString(c.Latitude)) || !lngPattern.MatchString(aws.ToString(c.Longitude)) {
					return invalid("%s %s: coordinates", k.name, k.t)
				}
				at := [2]string{*c.Latitude, *c.Longitude}
				if where[at] {
					return invalid("%s %s: two geoproximity records at %v", k.name, k.t, at)
				}
				where[at] = true
			}
		}
	}
	return nil
}

func (f *fakeAPI) ListResourceRecordSets(_ context.Context, in *route53.ListResourceRecordSetsInput, _ ...func(*route53.Options)) (*route53.ListResourceRecordSetsOutput, error) {
	if aws.ToString(in.HostedZoneId) != f.zone {
		return nil, &types.NoSuchHostedZone{}
	}
	if in.StartRecordIdentifier == nil && in.StartRecordType == "" {
		f.lists++
	}
	sets := slices.Clone(f.sets)
	slices.SortFunc(sets, compareSets)
	start := canon(types.ResourceRecordSet{Name: in.StartRecordName, Type: in.StartRecordType, SetIdentifier: in.StartRecordIdentifier})
	i, _ := slices.BinarySearchFunc(sets, start, compareSets)
	out := &route53.ListResourceRecordSetsOutput{ResourceRecordSets: sets[i:min(len(sets), i+f.page)]}
	if j := i + f.page; j < len(sets) {
		out.IsTruncated = true
		out.NextRecordName, out.NextRecordType, out.NextRecordIdentifier = sets[j].Name, sets[j].Type, sets[j].SetIdentifier
	}
	return out, nil
}

// compareSets is Route53's listing order: names with their labels
// reversed, then types, then identifiers.
func compareSets(a, b types.ResourceRecordSet) int {
	rev := func(s types.ResourceRecordSet) []string {
		ls := strings.Split(norm(aws.ToString(s.Name)), ".")
		slices.Reverse(ls)
		return ls
	}
	return cmp.Or(slices.Compare(rev(a), rev(b)), cmp.Compare(a.Type, b.Type), cmp.Compare(aws.ToString(a.SetIdentifier), aws.ToString(b.SetIdentifier)))
}

// answer is what Route53 answers a query for name and t from a client at
// lat, lng: the nearest geoproximity record, through its alias, then up to
// eight multivalue answer records.
func (f *fakeAPI) answer(name string, t types.RRType, lat, lng float64) []string {
	var ss []types.ResourceRecordSet
	for _, s := range f.sets {
		if keyOf(s) == (key{norm(name), t}) {
			ss = append(ss, s)
		}
	}
	if len(ss) == 0 {
		return nil
	}
	if policyOf(ss[0]) == geoproximity {
		best, bestKm := ss[0], -1.0
		for _, s := range ss {
			c := s.GeoProximityLocation.Coordinates
			la, _ := strconv.ParseFloat(*c.Latitude, 64)
			lo, _ := strconv.ParseFloat(*c.Longitude, 64)
			if km := geo.GreatCircleKm(lat, lng, la, lo); bestKm < 0 || km < bestKm {
				best, bestKm = s, km
			}
		}
		ss = []types.ResourceRecordSet{best}
	}
	var vs []string
	for _, s := range ss {
		if s.AliasTarget != nil {
			vs = append(vs, f.answer(*s.AliasTarget.DNSName, t, lat, lng)...)
			continue
		}
		for _, r := range s.ResourceRecords {
			vs = append(vs, *r.Value)
		}
	}
	slices.Sort(vs)
	return vs[:min(len(vs), 8)]
}

// canon is s as Route53 keeps it: names lower case and fully qualified.
func canon(s types.ResourceRecordSet) types.ResourceRecordSet {
	fq := func(p *string) *string {
		if p == nil {
			return nil
		}
		return aws.String(norm(*p) + ".")
	}
	s.Name = fq(s.Name)
	if s.AliasTarget != nil {
		t := *s.AliasTarget
		t.DNSName = fq(t.DNSName)
		s.AliasTarget = &t
	}
	return s
}
