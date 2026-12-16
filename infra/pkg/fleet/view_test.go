// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package fleet_test

import (
	"context"
	"errors"
	"math/rand/v2"
	"slices"
	"testing"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"github.com/MemeLabs/strims/infra/pkg/fleet"
)

type env struct {
	now time.Time
	as  *fleet.Accounts
	tel *fleet.Telemetry
}

func (e *env) Now() time.Time              { return e.now }
func (e *env) Accounts() *fleet.Accounts   { return e.as }
func (e *env) Telemetry() *fleet.Telemetry { return e.tel }
func (e *env) Price() cloud.Money          { return cloud.Money{Currency: "EUR"} }
func (e *env) Rand() *rand.Rand            { return rand.New(rand.NewPCG(1, 2)) }
func (e *env) Oracle() fleet.Oracle        { return nil }

// account sells plan p at l; its calls fail with err.
type account struct {
	name string
	err  *error
}

func (a *account) Name() string             { return a.name }
func (a *account) Vendor() cloud.Vendor     { return cloud.Hetzner }
func (a *account) Features() cloud.Features { return cloud.Features{} }

func (a *account) Catalog(context.Context) (*cloud.Catalog, error) {
	if *a.err != nil {
		return nil, *a.err
	}
	term := cloud.Term{Name: "hourly", Increment: time.Hour, Rate: cloud.Money{Amount: 0.1, Currency: "EUR"}}
	return &cloud.Catalog{
		Plans:     []cloud.Plan{{ID: "p", CPUs: 2, NICMbps: 200}},
		Locations: []cloud.Location{{ID: "l", Lat: 50, Lng: 8}},
		Offers:    []cloud.Offer{{Plan: "p", Location: "l", Terms: []cloud.Term{term}}},
	}, nil
}

func (a *account) Availability(context.Context) (*cloud.Availability, error) {
	if *a.err != nil {
		return nil, *a.err
	}
	return &cloud.Availability{Orderable: []cloud.PlanAt{{Plan: "p", Location: "l"}}}, nil
}

func (a *account) Usage(context.Context) (*cloud.Usage, error) { return nil, cloud.ErrUnsupported }

// TestViewStepsThroughADownAccount: an account whose calls fail leaves the
// view's offers and is named down; its relays keep its last catalog.
func TestViewStepsThroughADownAccount(t *testing.T) {
	var aErr, bErr error
	e := &env{
		now: time.Date(2027, 1, 4, 0, 0, 0, 0, time.UTC),
		as:  &fleet.Accounts{List: []fleet.Account{&account{"a", &aErr}, &account{"b", &bErr}}, FX: cloud.FX{Base: "EUR"}},
		tel: &fleet.Telemetry{Relays: []fleet.RelayReport{{ID: fleet.RelayID{Account: "b", Node: "1"}, Plan: "p", Location: "l", State: cloud.StateRunning}}},
	}
	vw := &fleet.Viewer{}
	view := func() *fleet.View {
		t.Helper()
		v, err := vw.View(context.Background(), e)
		if err != nil {
			t.Fatal(err)
		}
		return v
	}
	accounts := func(v *fleet.View) []string {
		var out []string
		for _, o := range v.Offerings {
			out = append(out, o.Account)
		}
		return out
	}
	aErr = errors.New("500")
	v := view()
	if !slices.Equal(v.Down, []string{"a"}) || !slices.Equal(accounts(v), []string{"b"}) {
		t.Errorf("a's catalog failing: down %v, offers of %v", v.Down, accounts(v))
	}
	aErr = nil
	e.now = e.now.Add(time.Minute)
	if v = view(); len(v.Down) != 0 || !slices.Equal(accounts(v), []string{"a", "b"}) {
		t.Errorf("a back: down %v, offers of %v", v.Down, accounts(v))
	}
	bErr = errors.New("timeout")
	e.now = e.now.Add(2 * time.Hour)
	v = view()
	if !slices.Equal(v.Down, []string{"b"}) || !slices.Equal(accounts(v), []string{"a"}) {
		t.Errorf("b's catalog failing: down %v, offers of %v", v.Down, accounts(v))
	}
	if r := v.Relays[fleet.RelayID{Account: "b", Node: "1"}]; r == nil || r.Plan.ID != "p" || r.CapacityMbps == 0 || r.Uncataloged {
		t.Errorf("b's relay %+v", r)
	}
}

func TestViewColdStartUncataloged(t *testing.T) {
	aErr := errors.New("500")
	id := fleet.RelayID{Account: "a", Node: "1"}
	e := &env{
		now: time.Date(2027, 1, 4, 0, 0, 0, 0, time.UTC),
		as:  &fleet.Accounts{List: []fleet.Account{&account{"a", &aErr}}, FX: cloud.FX{Base: "EUR"}},
		tel: &fleet.Telemetry{Relays: []fleet.RelayReport{{ID: id, Plan: "p", Location: "l", State: cloud.StateRunning}}},
	}
	vw := &fleet.Viewer{}
	v, err := vw.View(context.Background(), e)
	if err != nil {
		t.Fatal(err)
	}
	if r := v.Relays[id]; r == nil || !r.Uncataloged {
		t.Fatalf("cold-start down: relay %+v, want Uncataloged", r)
	}
	aErr = nil
	v, err = vw.View(context.Background(), e)
	if err != nil {
		t.Fatal(err)
	}
	if r := v.Relays[id]; r == nil || r.Uncataloged || r.Plan.ID != "p" || r.CapacityMbps == 0 {
		t.Fatalf("after recovery: relay %+v, want cataloged", r)
	}
}

// repriced is an account whose catalog is read as of asOf, its offer at
// rate.
type repriced struct {
	account
	asOf time.Time
	rate float64
}

func (a *repriced) Catalog(ctx context.Context) (*cloud.Catalog, error) {
	c, err := a.account.Catalog(ctx)
	if err != nil {
		return nil, err
	}
	c.AsOf = a.asOf
	c.Offers[0].Terms[0].Rate.Amount = a.rate
	return c, nil
}

// TestViewRebuildsOnANewReading: an account's offerings are rebuilt when its
// catalog's reading changes, and only then.
func TestViewRebuildsOnANewReading(t *testing.T) {
	var ok error
	t0 := time.Date(2027, 1, 4, 0, 0, 0, 0, time.UTC)
	a := &repriced{account: account{"a", &ok}, asOf: t0, rate: 0.1}
	e := &env{now: t0, as: &fleet.Accounts{List: []fleet.Account{a}, FX: cloud.FX{Base: "EUR"}}, tel: &fleet.Telemetry{}}
	vw := &fleet.Viewer{}
	rate := func() float64 {
		t.Helper()
		v, err := vw.View(context.Background(), e)
		if err != nil || len(v.Offerings) != 1 {
			t.Fatalf("View = %+v, %v", v, err)
		}
		return v.Offerings[0].Offer.Terms[0].Rate.Amount
	}
	if r := rate(); r != 0.1 {
		t.Errorf("first view's rate %v", r)
	}
	a.rate = 0.2
	if r := rate(); r != 0.1 {
		t.Errorf("the same reading rebuilt: rate %v", r)
	}
	a.asOf = t0.Add(time.Hour)
	if r := rate(); r != 0.2 {
		t.Errorf("a new reading kept rate %v", r)
	}
}

// committed is an account whose default term commits for a month.
type committed struct{ account }

func (a *committed) Catalog(ctx context.Context) (*cloud.Catalog, error) {
	c, err := a.account.Catalog(ctx)
	if err != nil {
		return nil, err
	}
	c.Offers[0].Terms[0] = cloud.Term{Name: "monthly", Increment: cloud.Month, Commitment: cloud.Month, Rate: cloud.Money{Amount: 5, Currency: "EUR"}}
	return c, nil
}

// TestViewBoundsCommitment: a commitment past MaxCommitment leaves the
// view's offers.
func TestViewBoundsCommitment(t *testing.T) {
	var ok error
	e := &env{
		now: time.Date(2027, 1, 4, 0, 0, 0, 0, time.UTC),
		as:  &fleet.Accounts{List: []fleet.Account{&account{"a", &ok}, &committed{account{"m", &ok}}}, FX: cloud.FX{Base: "EUR"}},
		tel: &fleet.Telemetry{},
	}
	for _, tc := range []struct {
		max  time.Duration
		want []string
	}{{0, []string{"a", "m"}}, {time.Hour, []string{"a"}}, {cloud.Month, []string{"a", "m"}}} {
		v, err := (&fleet.Viewer{MaxCommitment: tc.max}).View(context.Background(), e)
		if err != nil {
			t.Fatal(err)
		}
		var got []string
		for _, o := range v.Offerings {
			got = append(got, o.Account)
		}
		if !slices.Equal(got, tc.want) {
			t.Errorf("MaxCommitment %s: offers of %v, want %v", tc.max, got, tc.want)
		}
	}
}

// terms is an account selling its offer hourly and monthly.
type terms struct{ account }

func (a *terms) Catalog(ctx context.Context) (*cloud.Catalog, error) {
	c, err := a.account.Catalog(ctx)
	if err != nil {
		return nil, err
	}
	c.Offers[0].Terms = append(c.Offers[0].Terms, cloud.Term{Name: "monthly", Increment: cloud.Month, Commitment: cloud.Month, Rate: cloud.Money{Amount: 40, Currency: "EUR"}})
	return c, nil
}

// TestViewTerms: an offer gives an offering per term, priced on it, each
// bounded by MaxCommitment, and a relay gets its own term's.
func TestViewTerms(t *testing.T) {
	var ok error
	e := &env{
		now: time.Date(2027, 1, 4, 0, 0, 0, 0, time.UTC),
		as:  &fleet.Accounts{List: []fleet.Account{&terms{account{"a", &ok}}}, FX: cloud.FX{Base: "EUR"}},
		tel: &fleet.Telemetry{Relays: []fleet.RelayReport{
			{ID: fleet.RelayID{Account: "a", Node: "1"}, Plan: "p", Location: "l"},
			{ID: fleet.RelayID{Account: "a", Node: "2"}, Plan: "p", Location: "l", Term: "monthly"},
		}},
	}
	for _, tc := range []struct {
		max  time.Duration
		want []string
	}{{0, []string{"hourly", "monthly"}}, {time.Hour, []string{"hourly"}}} {
		v, err := (&fleet.Viewer{MaxCommitment: tc.max}).View(context.Background(), e)
		if err != nil {
			t.Fatal(err)
		}
		var got []string
		for _, o := range v.Offerings {
			got = append(got, o.Term.Name)
		}
		if !slices.Equal(got, tc.want) {
			t.Errorf("MaxCommitment %s: terms %v, want %v", tc.max, got, tc.want)
		}
		r1, r2 := v.Relays[fleet.RelayID{Account: "a", Node: "1"}], v.Relays[fleet.RelayID{Account: "a", Node: "2"}]
		if r1.Offering == nil || r1.Offering.Term.Name != "hourly" || r2.Offering == nil || r2.Offering.Term.Name != "monthly" {
			t.Errorf("MaxCommitment %s: relays' offerings %+v, %+v", tc.max, r1.Offering, r2.Offering)
		}
		if tc.max == 0 && (v.Offerings[0].PerMbps != 73.0/200 || v.Offerings[1].PerMbps != 40.0/200) {
			t.Errorf("per Mbps %v, %v; want %v, %v", v.Offerings[0].PerMbps, v.Offerings[1].PerMbps, 73.0/200, 40.0/200)
		}
	}
}
